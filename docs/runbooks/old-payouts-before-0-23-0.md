# The old payouts before 0.23.0

0.23.0 pays a merchant with one batch a banking day and holds no code that sends, follows or closes a payout of one payment. What the sender of 0.22.0 left has to be ended before the upgrade, decision [0322](../decisions/archive/0.23.0/0322-a-database-with-old-payouts-that-are-not-ended-does-not-start-and-the-ended-ones-are-kept-in-a-table-of-their-own.md). The states are in [flow-states](../flow-states.md#the-payouts-the-old-sender-left).

Read this page before the upgrade to 0.23.0, or when payment-service ended with `OLD_PAYOUTS_NOT_ENDED` or `NOT_UPGRADED_THROUGH_0_23_0`. 0.24.0 takes a database of 0.23.0 only, see [the upgrade to 0.24.0](#the-upgrade-to-0240).

## What the start of 0.23.0 does

1. payment-service brings the schema to that of 0.22.0 and checks [the handover of 0.21.0](payout-authority-cutover.md).
2. It reads what the old sender left, in one read-only transaction. When anything is left it ends with `OLD_PAYOUTS_NOT_ENDED`, the number of each kind and the address of this page. A database on the schema of 0.22.0 is not changed by that start.
3. It runs its own migrations. `0083` makes `old_payout` and `0084` copies every row of `payout` with its payment and attempt into it, value for value.
4. It reads once more. A payout that opened between step 2 and step 4 fails the copy or ends this start.

Every later start of 0.23.0 reads again, so a row that an instance of 0.22.0 wrote after the copy ends the next start with `OLD_PAYOUT_CHANGED_SINCE_IT_WAS_KEPT`.

## The order of the upgrade

1. [Stop every payout](payout-stop.md) with a block of every merchant. It stays until step 9.
2. With 0.22.0 still running, wait until every number of the query below is 0. End each kind as the table says. Under the stop 0.22.0 starts no payout and makes no next attempt, so a payment it quoted or whose attempt the bank cancelled does not end: lift the stop, wait for the payouts to end, stop every payout again and read the query again.
3. Check that no instance of 0.22.0 holds a request of a person that is not answered: no close, acknowledgement or new attempt is in flight.
4. Deploy 0.23.0 one service after the other in [the order of the rollout](payouts-by-batch.md#the-order-of-the-rollout): remittance-service, money-service, banking-service, payment-service. wallet-service comes after money-service, because its check of the top-ups ends `INCOMPLETE` beside an older one. Instances of 0.22.0 run beside it until the last one is replaced. The stop keeps them from starting a payout, and nothing of step 2 is left for them to follow.
5. Check that every instance of every service, and of each process that runs its jobs, runs 0.23.0. payment-service started, so nothing of step 2 is left.
6. Tell the merchants of before at once that they apply again. Until a merchant [is admitted](../api-contract.md#put-merchantsmerchantidadmission), 0.23.0 answers 400 `INVALID_MERCHANT` to its payments and pays it nothing, and what it is owed stays in the ledger, see [the limits](../limitations.md#payment-service). The admission has the payout account designated within about a minute, and the account is paid to after two banking days. A refused merchant [names its payout account itself](../api-contract.md#put-merchantsmerchantidpayout-account). The steps below do not wait for the merchants.
7. Have [the limits of the batches](payout-budget-limits.md) approved, the total first and the largest batch after it. The owner decides the amounts, and the database takes them only while the stop is in force. Without them no batch leaves after the lift, and approving them later needs another stop of every payout.
8. Read [the merchant reconciliation](merchant-reconciliation.md) and the [check of the payments against the ledger](payments-against-the-ledger.md) once more. Neither shows a difference.
9. Lift the stop, and follow [the first batches](payouts-by-batch.md#the-first-batches-after-a-lift).

Do not lift the stop while an instance of 0.22.0 runs. Nothing in the schema keeps that instance from writing a payout, see [the limits](../limitations.md).

## What is left

Run it in the database of payment-service on the schema of 0.22.0. It always answers one line for each kind. `OLD_PAYOUT_CLAIM_NOT_BOOKED` is not in it, because 0.22.0 books a claim within its next run, and only the start tells whether one is left. On a later schema the start of payment-service tells the same numbers.

```sql
SELECT 'OLD_PAYOUT_OPEN' AS left_as, count(*) FROM payout
WHERE payout_status IN ('UNCONFIRMED', 'PROCESSING', 'NEEDS_REVIEW')
UNION ALL
SELECT 'OLD_PAYOUT_CLOSED_WITHOUT_THE_BANK', count(*) FROM payout
WHERE payout_status = 'CLOSED_AS_NOT_PAID' AND closed_without_the_bank
  AND bank_answered_after_close_at IS NULL
UNION ALL
SELECT 'OLD_PAYOUT_NOT_ACKNOWLEDGED', count(*) FROM payout
WHERE payout_status IN ('CLOSED_BUT_PAID', 'PAID_DESPITE_REFUSAL') AND acknowledged_at IS NULL
UNION ALL
SELECT 'OLD_PAYOUT_WITHOUT_A_PUBLIC_ID', count(*) FROM payout WHERE public_id IS NULL
UNION ALL
SELECT 'OLD_PAYOUT_NOT_OF_ONE_PAYMENT', count(*) FROM payout
WHERE (SELECT count(*) FROM payout_payment WHERE payout_payment.payout_id = payout.payout_id) <> 1
UNION ALL
SELECT 'PAYMENT_PAID_OUT_NOT_SETTLED or PAYMENT_NOT_PAID_OUT', count(*) FROM payment
WHERE payment_status = 'PAID'
  AND (payout_owed IS NOT NULL OR payout_started_at IS NOT NULL
       OR EXISTS (SELECT 1 FROM payout_payment WHERE payout_payment.payment_id = payment.payment_id)
       OR EXISTS (SELECT 1 FROM payout_preparation WHERE payout_preparation.payment_id = payment.payment_id));
```

| Code of the start | What it is | How it ends |
| --- | --- | --- |
| `OLD_PAYOUT_OPEN` | A payout that is `UNCONFIRMED`, `PROCESSING` or `NEEDS_REVIEW` | 0.22.0 asks the bank until it answers. A person closes one in `NEEDS_REVIEW` on the Payouts page of the settlement site of 0.22.0. While the bank answers that it still processes a payout, it stays `PROCESSING` and no page of 0.22.0 ends it: wait for the bank, or go [the way of a payment 0.22.0 cannot pay](#a-payment-0220-cannot-pay) |
| `OLD_PAYOUT_CLOSED_WITHOUT_THE_BANK` | A payout a person closed as not paid before the bank answered, and the bank has not answered since | 0.22.0 keeps asking the bank. The row ends when the bank answers that it did not pay, or as `CLOSED_BUT_PAID` |
| `OLD_PAYOUT_NOT_ACKNOWLEDGED` | A `CLOSED_BUT_PAID` or `PAID_DESPITE_REFUSAL` payout no person acknowledged | A person acknowledges it on the Payouts page of the settlement site of 0.22.0, which the one of 0.23.0 no longer does |
| `OLD_PAYOUT_CLAIM_NOT_BOOKED` | A payout the bank paid beside another paid attempt of its payment, and the claim on the bank is not in the ledger | 0.22.0 books the claim in its next run |
| `PAYMENT_PAID_OUT_NOT_SETTLED` | A `PAID` payment with an attempt that moved money | 0.22.0 settles it in its next run |
| `PAYMENT_NOT_PAID_OUT` | A `PAID` payment the old sender quoted, started, prepared or tried and did not pay | 0.22.0 pays it out while the payouts are not stopped. Let them end as step 2 says. One that 0.22.0 cannot pay, such as a payout the bank refused for its account, is [handed over by a commit before 0.23.0](#a-payment-0220-cannot-pay) |
| `OLD_PAYOUT_HANDOVER_NOT_ENDED` | A handover to the batches that was asked and not taken, or was refused | End it with the build that asked it. This release holds no handover |
| `OLD_PAYOUT_NOT_OF_ONE_PAYMENT` | A payout with no payment or with more than one | No release wrote such a row. Stop and tell the owner with the rows |
| `OLD_PAYOUT_WITHOUT_A_PUBLIC_ID` | A payout of before 0.20.0 without a public id | 0.22.0 gives it one, watch `jaypay_payment_public_ids_missing` |
| `OLD_PAYOUT_CHANGED_SINCE_IT_WAS_KEPT` | A row of `payout` that `old_payout` does not hold as it is | An instance of 0.22.0 wrote after the copy. See [a payout changed after it was kept](#a-payout-changed-after-it-was-kept) |

A payment that is `PAID` and that no sender touched is not counted. The batches take it.

## A payment 0.22.0 cannot pay

0.22.0 cannot end every payment: a payout the bank refused for its account stays refused as long as the account of the merchant is wrong. No release hands such a payment over to the batches, because the code for it was deleted before 0.23.0, decision [0323](../decisions/archive/0.23.0/0323-the-sender-of-one-payout-for-each-payment-is-deleted.md). One commit of `main` does, `dc5714fa9262d6055d16a29fc2fceb93e1cbfd02`, and the whole rehearsal of the cutover passed on it.

1. Tell the owner. This is a cutover on images built from a commit and not from a release.
2. Build and run that commit and follow [its own runbook](https://github.com/chrysaor/jaypay-rs/blob/dc5714fa9262d6055d16a29fc2fceb93e1cbfd02/docs/runbooks/payout-sender-cutover.md) under a stop of every payout: the closure, then a handover of each payment that is left. From that point no instance of 0.22.0 is started again.
3. Read the numbers again. `OLD_PAYOUT_HANDOVER_NOT_ENDED` has to be 0 too, and only that commit ends a handover.
4. Go on with step 4 of the order above, from that commit to 0.23.0. A payment that was handed over is paid by the batch of its merchant, once the merchant was admitted.

A payout the bank keeps processing is ended first, as that runbook says under the preview: by the answer of the bank, or by a void once the bank said that the transfer did not arrive and will not.

## A payout changed after it was kept

`OLD_PAYOUT_CHANGED_SINCE_IT_WAS_KEPT` ends a start when `payout` has a row that `old_payout` does not hold value for value: a payout that an instance of 0.22.0 opened or changed after migration `0084` copied the table. Only a start reads this. The instances of 0.23.0 that already run go on, and their lists, exports and reconciliation show the payout as it was copied, or not at all.

1. [Stop every payout](payout-stop.md) with a block of every merchant, if the stop of the upgrade was lifted.
2. Stop every instance of payment-service 0.22.0 and end its sessions. Nothing else changes what the start compares.
3. Do not start the instances of 0.23.0 that run again on purpose: each is refused until the rows agree. A pod that is started again waits with this code in its log.
4. List the rows:

```sql
SELECT payout.payout_id, payout.payout_status, payout.requested_at, payout.answered_at,
       kept.payout_id IS NOT NULL AS was_kept, kept.payout_status AS kept_status
FROM payout LEFT JOIN old_payout kept ON kept.payout_id = payout.payout_id
WHERE kept.payout_id IS NULL
   OR (kept.payout_status, kept.answered_at, kept.refusal_code, kept.refusal_message,
       kept.acknowledged_at, kept.closed_without_the_bank, kept.bank_answered_after_close_at,
       kept.claim_booked_at)
      IS DISTINCT FROM
      (payout.payout_status::text, payout.answered_at, payout.refusal_code, payout.refusal_message,
       payout.acknowledged_at, payout.closed_without_the_bank, payout.bank_answered_after_close_at,
       payout.claim_booked_at)
ORDER BY payout.payout_id;
```

5. Bring the rows to the owner, with the request id of each and what the bank says of its transfer.

No request, setting or job of 0.23.0 copies a row a second time, and this page has no step that makes the next start pass. Do not edit `old_payout` or `payout` by hand, do not delete a row, and do not take the service back to 0.22.0, see [the oldest release to go back to](release-flow.md#the-oldest-release-to-go-back-to). The rows are corrected by a release the owner decides on, see [the limits](../limitations.md).

## A payment 0.22.0 quoted after the upgrade

An instance of payment-service 0.22.0 that runs after the payouts were kept can quote a paid payment without writing a row of `payout`. Beside a money-service of 0.22.0 it also records the payout in the ledger. A money-service of 0.23.0 answers 404 to that record, decision [0325](../decisions/archive/0.23.0/0325-a-merchant-is-paid-by-batch-and-in-no-other-way.md), so the ledger holds nothing of it and the instance asks again at each run. No start reads that. The batches take a quoted payment only with the mark they write themselves, so the payment stays `PAID` and no run pays it.

The Unpaid payments page of the settlement site and `GET /settlement/unpaid-payments` list it with the reason `PAYOUT_QUOTED_OUTSIDE_THE_BATCHES`, before any other reason, `jaypay_settlement_unpaid_payments` counts it under that reason and `PaidPaymentNotPaidOut` fires an hour after its payout was due.

1. [Stop every payout](payout-stop.md) and stop every instance of payment-service 0.22.0.
2. List the payments:

```sql
SELECT payment.payment_id, payment.franchise_id, payment.payout_owed, payment.payout_offset,
       payment.payout_started_at, payment.payout_posted_at
FROM payment
WHERE payment.payment_status = 'PAID' AND payment.payout_owed IS NOT NULL
  AND NOT EXISTS (SELECT 1 FROM payout_preparation started
                  WHERE started.payment_id = payment.payment_id AND started.claimed_at IS NULL
                    AND started.batch_source IS NOT NULL)
  AND NOT EXISTS (SELECT 1 FROM payout_batch_payment linked WHERE linked.payment_id = payment.payment_id)
ORDER BY payment.payment_id;
```

3. Bring the rows to the owner, with what the ledger holds for the payout of each and what the bank says of `settlement-<paymentId>`.

No request of 0.23.0 hands such a payment to the batches. Do not change `payment` or `payout_preparation` by hand: a batch that takes a payment whose transfer of 0.22.0 left the bank pays the merchant twice.

## After the upgrade

`payout`, `payout_payment` and `old_payout_handover` stay as they are in 0.23.0, so that an instance of 0.22.0 does not fail during the rollout. After its start 0.23.0 reads `old_payout_handover` only in the check against the ledger, for a payout that a candidate of 0.23.0 handed over, and nothing else of them. 0.25.0 drops them.

## The upgrade to 0.24.0

payment-service 0.24.0 holds no check of the old payouts at its start, decision [0328](../decisions/0328-payment-service-checks-the-old-payouts-once-in-a-migration-and-refuses-a-database-that-skipped-0-23-0-before-it-migrates.md). It upgrades a database of 0.23.0 and no other. Deploy it after every instance of payment-service runs 0.23.0 and no instance of 0.22.0 is left.

1. Before a migration runs, the start reads which migrations the database holds. When it holds any and not `0084`, the last one of 0.23.0, the start ends with `NOT_UPGRADED_THROUGH_0_23_0` and changes nothing. Go back to the release the database is of, follow [the order of the upgrade](#the-order-of-the-upgrade) to 0.23.0 and start 0.24.0 after it.
2. Migration `0085` reads `payout`, `payout_payment`, `old_payout`, `old_payout_handover`, `payout_stop`, `refund_line_authority` and `payout_authority` once. When old work is left it raises one of the codes below, the database stays at `0084` with every row, and payment-service ends. Keep payment-service on 0.23.0, which runs on this database, until the work is ended.
3. After migration `0085` no start and no read of 0.24.0 names those tables but `old_payout` and `payout_authority`. An instance of 0.22.0 that writes a payout then is seen by nobody, so none may run.

| Code of migration `0085` | What it found | How it ends |
| --- | --- | --- |
| `OLD_PAYOUTS_NOT_ENDED` with `OLD_PAYOUT_OPEN`, `OLD_PAYOUT_CLOSED_WITHOUT_THE_BANK`, `OLD_PAYOUT_NOT_ACKNOWLEDGED`, `OLD_PAYOUT_CLAIM_NOT_BOOKED`, `OLD_PAYOUT_NOT_OF_ONE_PAYMENT` or `OLD_PAYOUT_WITHOUT_A_PUBLIC_ID` | A row of `payout` of that kind, as [the table above](#what-is-left) says | An instance of 0.22.0 wrote after 0.23.0 started. See [a payout changed after it was kept](#a-payout-changed-after-it-was-kept) |
| `OLD_PAYOUTS_NOT_ENDED` with `OLD_PAYOUT_CHANGED_SINCE_IT_WAS_KEPT` | A row of `payout` that `old_payout` does not hold as it is | See [a payout changed after it was kept](#a-payout-changed-after-it-was-kept) |
| `OLD_PAYOUTS_NOT_ENDED` with `OLD_PAYOUT_HANDOVER_NOT_ENDED` | A handover that was asked or refused and not taken | End it with the build that asked it, see [a payment 0.22.0 cannot pay](#a-payment-0220-cannot-pay) |
| `OLD_PAYOUTS_NOT_ENDED` with `OLD_PAYOUT_HANDOVER_WITHOUT_ITS_MARK` | A payment with a row of `old_payout` that has a taken handover and not the `batch_source` `HANDOVER` in `payout_preparation`, or that mark and no taken handover | No release wrote such a row. List the payments with the query below and bring them to the owner. Do not change a row by hand |
| `REFUND_LINE_NOT_TURNED`, `HANDOVER_NOT_ENDED`, `NOT_HANDED_OVER` | What 0.21.0 left, as [the handover of 0.21.0](payout-authority-cutover.md) says | 0.23.0 does not start on such a database either. Run 0.21.0 on it, then 0.22.0 and 0.23.0 |

```sql
SELECT tried.payment_id, handed.handed_over_at, prepared.batch_source
FROM (SELECT DISTINCT payment_id FROM old_payout) tried
LEFT JOIN old_payout_handover handed ON handed.payment_id = tried.payment_id
LEFT JOIN payout_preparation prepared ON prepared.payment_id = tried.payment_id
WHERE (handed.handed_over_at IS NOT NULL) <> (prepared.batch_source IS NOT DISTINCT FROM 'HANDOVER')
ORDER BY tried.payment_id;
```

The message of a migration reaches the log through sqlx, so it begins with the number of the migration and the code follows.

`OLD_PAYOUT_EVIDENCE_NOT_TOLD` in the log of banking-service 0.24.0: its migration `0037` found an answer of the bank in `payout_movement_delivery` or `payout_cancellation_delivery` that the ledger did not take, and dropped nothing. No release after 0.22.0 delivers one. Keep banking-service on 0.23.0, read the rows and what the bank says of `attempt_key`, and bring them to the owner. Do not delete a row to make the migration pass.

## The migration of money-service 0.24.0

money-service 0.24.0 reads no table of the payouts of one payment, decision [0329](../decisions/0329-money-service-reads-no-table-of-the-payouts-of-one-payment-and-refuses-a-database-where-one-still-decides.md). Its migration `0116` looks once, under the lock of the payout limits and with the five tables locked against a write, whether one of those payouts still decides something, and changes nothing when one does. The states are in [flow-states](../flow-states.md#what-the-payout-of-one-payment-left-at-the-ledger-and-at-the-bank). 0.23.0 goes on running on the database as it is.

| The log of `money-migrate` says | What it is | What to do |
| --- | --- | --- |
| `OLD_PAYOUT_NOT_RESOLVED` | A row of `payout_reservation` has a row in `payout_evidence_hold`, or has neither a movement nor a cancellation | No release after 0.22.0 ends it. Keep money-service on 0.23.0 and bring the rows of the first query to the owner, with what the bank says of each `attempt_key`. Do not delete or add a row to make the migration pass |
| `OLD_PAYOUT_NOT_COMPARED_WITH_THE_BANK` | The cash comparison of 0.23.0 has not walked the entry `confirmed:payout:<payment>` of a reserved payout, or walked it and has not matched it although the payout moved and neither came back nor was cancelled, or an open item of another entry carries its `attempt_key` | Keep money-service on 0.23.0 and let its cash comparison run, see [the matching](../flow-states.md#lines-of-the-bank-and-entries-of-the-ledger-matched-by-request). It walks an entry at its next look and matches it once the statement of its day is pinned and the day was compared. Run the migration again when the second query answers no row. A row that stays is a difference between the ledger and the bank: bring it to the owner |

```sql
SELECT reserved.payment_id, reserved.attempt_key,
       EXISTS (SELECT FROM payout_evidence_hold held WHERE held.payment_id = reserved.payment_id) AS held,
       EXISTS (SELECT FROM payout_movement moved WHERE moved.payment_id = reserved.payment_id) AS moved,
       EXISTS (SELECT FROM payout_cancellation cancelled WHERE cancelled.payment_id = reserved.payment_id) AS cancelled
FROM payout_reservation reserved
WHERE EXISTS (SELECT FROM payout_evidence_hold held WHERE held.payment_id = reserved.payment_id)
   OR (NOT EXISTS (SELECT FROM payout_movement moved WHERE moved.payment_id = reserved.payment_id)
       AND NOT EXISTS (SELECT FROM payout_cancellation cancelled WHERE cancelled.payment_id = reserved.payment_id))
ORDER BY reserved.payment_id;
```

```sql
SELECT reserved.payment_id, reserved.attempt_key, line.line_id, entry.recorded_at,
       item.item_id, item.state, item.detail, item.closed_at
FROM payout_reservation reserved
JOIN ledger_entry entry ON entry.entry_key = 'confirmed:payout:' || reserved.payment_id
JOIN ledger_line line ON line.entry_key = entry.entry_key AND line.account_type = 'BANK'
LEFT JOIN cash_item item ON item.line_id = line.line_id
WHERE entry.posting_xid IS NOT NULL
  AND NOT EXISTS (SELECT FROM cash_genesis genesis
                  WHERE entry.recorded_at < genesis.ledger_cut_off
                    AND entry.posting_xid < genesis.ledger_watermark)
  AND (item.item_id IS NULL
       OR (item.closed_at IS NULL
           AND EXISTS (SELECT FROM payout_movement moved WHERE moved.payment_id = reserved.payment_id)
           AND NOT EXISTS (SELECT FROM payout_return returned WHERE returned.payment_id = reserved.payment_id)
           AND NOT EXISTS (SELECT FROM payout_cancellation cancelled WHERE cancelled.payment_id = reserved.payment_id)))
UNION ALL
SELECT reserved.payment_id, reserved.attempt_key, item.line_id, item.occurred_at,
       item.item_id, item.state, item.detail, item.closed_at
FROM payout_reservation reserved
JOIN cash_item item ON item.request_id = reserved.attempt_key
WHERE item.side = 'LEDGER' AND item.closed_at IS NULL
  AND item.entry_key <> 'confirmed:payout:' || reserved.payment_id
ORDER BY payment_id;
```

A database whose cash comparison never began has no row in `cash_genesis`, and the second query then lists every reserved payout with an entry. The comparison begins with [the first statement and compared day](../flow-states.md#lines-of-the-bank-and-entries-of-the-ledger-matched-by-request), under 0.23.0.
