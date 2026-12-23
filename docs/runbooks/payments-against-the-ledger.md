# The check of the payments against the ledger

`PaymentsDifferFromTheLedger`, `FailedPaymentWasDebited`, `PaymentsNotCheckedAgainstTheLedger` and `PaymentStaysOpen`. payment-service compares each payment with what the ledger keeps of its debit, in passes that start every hour. It stops no payment, no refund and no payout, and mends nothing. The states are in [../flow-states.md](../flow-states.md#check-of-the-payments-against-the-ledger), and what a `PASS` does not say is in [../limitations.md](../limitations.md#payment-service).

No endpoint and no page lists the passes and the findings yet. Read them in the database `payment`:

```sql
SELECT finding_id, payment_id, kind, passes_seen, first_seen_at, last_seen_at, payment_service, ledger
FROM payment_ledger_finding WHERE cleared_at IS NULL AND kind <> 'STILL_OPEN' ORDER BY finding_id DESC LIMIT 50;

SELECT pass_id, phase, result, gave_up, compare_from, compared_to, compare_until, payments_read, matched, still_open,
       differing, not_compared, findings, asks_failed, started_at, moved_at, ended_at
FROM payment_ledger_pass ORDER BY pass_id DESC LIMIT 10;
```

Do not change or delete a row of the two tables. A finding is cleared only by a pass that reads the same payment again and no longer finds it, up to an hour after what differed was mended. Nothing accepts a finding that cannot be mended yet, so its alert stays.

## A payment differs

`payment_service` and `ledger` hold what each side showed when the pass looked. The debit of the payment `<id>` is `payment-<id>-decrease` in the ledger.

1. `PAYMENT_WITHOUT_A_DEBIT`: the payment is `PAID` or `SETTLED` and the ledger keeps no debit, a refused one or a voided one. The merchant is owed money that no wallet gave. The ledger refuses its payout.
2. `DEBIT_DIFFERS`: the payer, the merchant, the price, the fee or the currency is not the same. When two payments show it at once, compare them with each other: the ledger may hold them the other way around.
3. `LEDGER_EVIDENCE_BROKEN`: the records the ledger keeps of the debit contradict each other or one is missing. `ledger` names the reason, see [the contract](../api-contract.md#post-ledgerpayment-records). `NO_COMMAND` for a debit from before 0.18.0 and `NO_EVENT` for one from before 0.13.0 say only that the release of that time did not write the record.
4. `DEBIT_WITHOUT_A_PAYMENT`: the row of a payment the check kept open is gone and the ledger has its debit. No code of payment-service deletes a payment, so ask what changed the database.
5. Keep both values of the finding and report the payment id. Correct the ledger only through an [adjustment](approval-by-amount.md), never by a change of its rows.

After a restore of either database, find out what was lost before anything is corrected.

## A failed payment was debited

`DEBIT_OF_A_FAILED_PAYMENT`: the member was told that the payment failed, and the ledger took the price. The merchant is not paid for it.

1. Check that the payment is still `FAILED` and that the ledger still has the entry `payment-<id>-decrease`.
2. Check that nobody gave the money back already, such as with an adjustment that names the payment.
3. Give the price back to the payer with an [adjustment](approval-by-amount.md) that names the payment. The finding stays open afterwards, because the debit and the payment are still what they were.

## No pass ends whole

1. `result` `INCOMPLETE` with `not_compared` above 0: read the open findings of the kind `NOT_COMPARED`. When `payment_service` says that the payment has a status this build does not know, or a price and a fee that cannot be, that row is the reason. It is looked at again by every pass, the other payments are compared, and no pass ends as `PASS` until it can be read. When `ledger` says that money-service did not answer, the ledger fails for that payment alone while it answers about others.
2. `INCOMPLETE` with `gave_up`: the ledger answered nothing for 30 minutes. Payments up to `compared_to` were compared, and the next pass goes on from there. Check money-service. One of a release before 0.22.0 does not know the question and answers 404, so upgrade money-service first.
3. A pass that has not ended, with `asks_failed` 8 and a `moved_at` that stands still, waits for the ledger and asks again every minute. The `WARN` of the worker `check-payments-against-the-ledger` holds `why`.
4. A pass that has not ended and moves has many payments to read, as the first one after an upgrade, which reads every payment there is. `compared_to` against `compare_until` tells how far it is.
5. No row at all: read the log of the worker.

## A payment stays open

The payment is `REQUESTED`, which is no difference. `ledger` tells what became of its debit when the pass looked: `DEBITED` when the answer of the ledger was lost, `NOTHING` when the debit never arrived. The sweep ends such a payment by itself up to five times. After that finish it on the Reviews page, see [Payment](../flow-states.md#payment).

```sql
SELECT finding.payment_id, payment.payment_status, payment.requested_at, payment.sweep_attempts, finding.ledger
FROM payment_ledger_finding finding JOIN payment USING (payment_id)
WHERE finding.kind = 'STILL_OPEN' AND finding.cleared_at IS NULL ORDER BY payment.requested_at LIMIT 50;
```
