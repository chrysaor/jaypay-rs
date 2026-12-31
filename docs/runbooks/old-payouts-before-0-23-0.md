# The old payouts before 0.23.0

0.23.0 pays a merchant with one batch a banking day and holds no code that sends, follows or closes a payout of one payment. What the sender of 0.22.0 left has to be ended before the upgrade, decision [0322](../decisions/0322-a-database-with-old-payouts-that-are-not-ended-does-not-start-and-the-ended-ones-are-kept-in-a-table-of-their-own.md). The states are in [flow-states](../flow-states.md#the-payouts-the-old-sender-left).

Read this page before the upgrade to 0.23.0, or when payment-service ended with `OLD_PAYOUTS_NOT_ENDED`.

## What the start does

1. payment-service brings the schema to that of 0.22.0 and checks [the handover of 0.21.0](payout-authority-cutover.md).
2. It reads what the old sender left, in one read-only transaction. When anything is left it ends with `OLD_PAYOUTS_NOT_ENDED`, the number of each kind and the address of this page. A database on the schema of 0.22.0 is not changed by that start.
3. It runs its own migrations. `0083` makes `old_payout` and `0084` copies every row of `payout` with its payment and attempt into it, value for value.
4. It reads once more. A payout that opened between step 2 and step 4 fails the copy or ends this start.

Every later start reads again, so a row that an instance of 0.22.0 wrote after the copy ends the next start with `OLD_PAYOUT_CHANGED_SINCE_IT_WAS_KEPT`.

## The order of the upgrade

1. [Stop every payout](payout-stop.md) with a block of every merchant. It stays until step 6.
2. With 0.22.0 still running, wait until the query below answers no row. End each kind as the table says.
3. Check that no instance of 0.22.0 holds a request of a person that is not answered: no close, acknowledgement or new attempt is in flight.
4. Deploy 0.23.0. Instances of 0.22.0 run beside it until the last one is replaced. The stop keeps them from starting a payout, and nothing of step 2 is left for them to follow.
5. Check that every instance runs 0.23.0 and that the query answers no row.
6. Lift the stop.

Do not lift the stop while an instance of 0.22.0 runs. Nothing in the schema keeps that instance from writing a payout, see [the limits](../limitations.md).

## What is left

Run it in the database of payment-service on the schema of 0.22.0. On a later schema the start of payment-service tells the same numbers.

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
SELECT 'PAID_PAYMENT_OF_THE_OLD_SENDER', count(*) FROM payment
WHERE payment_status = 'PAID'
  AND (payout_owed IS NOT NULL OR payout_started_at IS NOT NULL
       OR EXISTS (SELECT 1 FROM payout_payment WHERE payout_payment.payment_id = payment.payment_id)
       OR EXISTS (SELECT 1 FROM payout_preparation WHERE payout_preparation.payment_id = payment.payment_id));
```

| Code of the start | What it is | How it ends |
| --- | --- | --- |
| `OLD_PAYOUT_OPEN` | A payout that is `UNCONFIRMED`, `PROCESSING` or `NEEDS_REVIEW` | 0.22.0 asks the bank until it answers. A person closes one in `NEEDS_REVIEW` on the Payouts page of the settlement site |
| `OLD_PAYOUT_CLOSED_WITHOUT_THE_BANK` | A payout a person closed as not paid before the bank answered, and the bank has not answered since | 0.22.0 keeps asking the bank. The row ends when the bank answers that it did not pay, or as `CLOSED_BUT_PAID` |
| `OLD_PAYOUT_NOT_ACKNOWLEDGED` | A `CLOSED_BUT_PAID` or `PAID_DESPITE_REFUSAL` payout no person acknowledged | A person acknowledges it on the Payouts page |
| `OLD_PAYOUT_CLAIM_NOT_BOOKED` | A payout the bank paid beside another paid attempt of its payment, and the claim on the bank is not in the ledger | 0.22.0 books the claim in its next run |
| `PAYMENT_PAID_OUT_NOT_SETTLED` | A `PAID` payment with an attempt that moved money | 0.22.0 settles it in its next run |
| `PAYMENT_NOT_PAID_OUT` | A `PAID` payment the old sender quoted, started, prepared or tried and did not pay | 0.22.0 pays it out while the payouts are not stopped. Let them end before step 1, or hand them over with a candidate of 0.23.0 that still holds the handover |
| `OLD_PAYOUT_HANDOVER_NOT_ENDED` | A handover to the batches that was asked and not taken, or was refused | End it with the build that asked it. This release holds no handover |
| `OLD_PAYOUT_NOT_OF_ONE_PAYMENT` | A payout with no payment or with more than one | No release wrote such a row. Stop and tell the owner with the rows |
| `OLD_PAYOUT_WITHOUT_A_PUBLIC_ID` | A payout of before 0.20.0 without a public id | 0.22.0 gives it one, watch `jaypay_payment_public_ids_missing` |
| `OLD_PAYOUT_CHANGED_SINCE_IT_WAS_KEPT` | A row of `payout` that `old_payout` does not hold as it is | An instance of 0.22.0 wrote after the copy. Stop every payout, stop that instance and tell the owner with the rows. Do not edit `old_payout` by hand |

A payment that is `PAID` and that no sender touched is not counted. The batches take it.

## After the upgrade

`payout`, `payout_payment` and `old_payout_handover` stay as they are in 0.23.0, so that an instance of 0.22.0 does not fail during the rollout. Nothing of 0.23.0 reads them after its start, and 0.24.0 drops them.
