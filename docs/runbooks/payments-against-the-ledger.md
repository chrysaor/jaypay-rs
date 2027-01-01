# The check of the payments against the ledger

`PaymentsDifferFromTheLedger`, `FailedPaymentWasDebited`, `RefundDiffersFromTheLedger`, `PaymentsNotCheckedAgainstTheLedger`, `PaymentLedgerWentBack`, `PaymentLedgerWalkHeldBack`, `PaymentStaysOpen` and `RefundStaysOpen`. payment-service compares each payment with what the ledger keeps of its debit and of its payout, each refund with what the ledger recorded of it, and looks for the payment or the refund of each new entry of the journal, in passes that start every hour. It stops no payment and no refund, and mends nothing. A finding about a payout [stops the payouts of its merchant](#a-payout-differs). The states are in [../flow-states.md](../flow-states.md#check-of-the-payments-against-the-ledger), and what a `PASS` does not say is in [../limitations.md](../limitations.md#payment-service).

Read it on the Payment ledger check page of the admin console, which shows the passes with what each read and why one is not whole, and the findings, or through the gateway:

- `GET /payment/ledger-findings` lists the findings the alerts count, with `state=accepted`, `not-compared`, `still-open` or `all` the others, see [the contract](../api-contract.md#get-paymentledger-findings).
- `GET /payment/ledger-passes` lists the passes, the newest first. The names of the columns below are its fields in camel case, such as `walkStoppedBy` for `walk_stopped_by`.

Do not change or delete a row of `payment_ledger_pass`, `payment_ledger_finding`, `payment_ledger_finding_action`, `payment_ledger_late_debit`, `payment_ledger_late_refund`, `payment_ledger_late_payout` or `payment_ledger_lap`. A finding is cleared only by a pass that reads the same payment or refund or asks for the same entry again and no longer finds it, up to an hour after what differed was mended. One that nothing can mend is [accepted](#accept-a-finding-nothing-can-mend).

## A payment differs

`paymentService` and `ledger` hold what each side showed when the pass looked. A finding with a `lastAction` `ACCEPT` was accepted before and shows something else now: compare it with the values in `lastAction`. The debit of the payment `<id>` is `payment-<id>-decrease` in the ledger.

1. `PAYMENT_WITHOUT_A_DEBIT`: the payment is `PAID` or `SETTLED` and the ledger keeps no debit, a refused one or a voided one. The merchant is owed money that no wallet gave. The ledger refuses its payout.
2. `DEBIT_DIFFERS`: the payer, the merchant, the price, the fee or the currency is not the same. When two payments show it at once, compare them with each other: the ledger may hold them the other way around.
3. `LEDGER_EVIDENCE_BROKEN`: the records the ledger keeps of the debit contradict each other or one is missing. `ledger` names the reason, see [the contract](../api-contract.md#post-ledgerpayment-records). `NO_COMMAND` for a debit from before 0.18.0 and `NO_EVENT` for one from before 0.13.0 say only that the release of that time did not write the record.
4. `DEBIT_WITHOUT_A_PAYMENT` with a `paymentId`: the ledger has the debit of a payment that does not exist. No code of payment-service deletes a payment, so ask what changed the database, such as a restore of `payment` to an earlier state.
   With an `entryKey` and no `paymentId`: an entry takes from a wallet and gives to a merchant or the fee revenue, or has a key like that of a debit, and no payment can have that key. `ledger` holds its lines, so the owner of `WALLET` was debited and that of `MERCHANT_PAYABLES` credited. Find in money-service what posted it by the key. It is also the entry of a hold or an adjustment whose command no longer names it, and the finding clears once the command does.
   When `paymentService` says that the ledger gives no payout this key, the entry has a key that begins like one of a payout, such as `payout:` or `confirmed:payout:`, and names no payment. The only such key a request of money-service can write is that of a payout for a payment id that is not above 0, so ask what changed the database of the ledger. The finding clears once the ledger no longer has the entry.
5. Keep both values of the finding and report the payment id. Correct the ledger only through an [adjustment](approval-by-amount.md), never by a change of its rows.

After a restore of either database, find out what was lost before anything is corrected.

## A failed payment was debited

`DEBIT_OF_A_FAILED_PAYMENT`: the member was told that the payment failed, and the ledger took the price. The merchant is not paid for it.

1. Check that the payment is still `FAILED` and that the ledger still has the entry `payment-<id>-decrease`.
2. Check that nobody gave the money back already, such as with an adjustment that names the payment.
3. Give the price back to the payer with an [adjustment](approval-by-amount.md) that names the payment. The finding stays open afterwards, because the debit and the payment are still what they were.
4. Only once that adjustment is recorded, and not while it still [waits for an approval](approval-by-amount.md), [accept](#accept-a-finding-nothing-can-mend) the finding, with the id of the adjustment request as `reference`. An acceptance gives nothing back and only ends the alert, and nothing checks that the reference names a refund. When step 2 found that the money was given back before, the reference is that adjustment.

## A refund differs

A finding with a `refundId`, and `REFUNDS_OVER_THE_PAYMENT`, which names the payment alone. The entry of the refund `<refundId>` of the payment `<paymentId>` is `refund:<paymentId>:<refundId>` in the ledger. Read `ledger` and `paymentService` of the finding first, and do not refund the payment again and do not close the refund before the case is clear.

1. `ENTRY_OF_A_REFUND_NOT_MADE`: the ledger gave the money to the payer in `ledger`, and payment-service says that the refund is `REFUSED` or waits for an approval. Do not refuse it: that gives the amount back to what is refundable, and the next refund pays the payer twice. When it is `AWAITING_APPROVAL`, no attempt was ever sent, so the entry came another way: leave the refund open, find who wrote the entry from its key and `recordedAt`, and tell the owner of the merchant's money. When it is `REFUSED` already, look with `GET /settlement/refunds` whether the payment was refunded again since, and tell the owner of the merchant's money.
2. `REFUND_WITHOUT_AN_ENTRY`: the payer was told that the money is back, and the ledger has nothing of it. Ask first whether the ledger was [restored](#the-ledger-went-back). If not, the payer is owed `amount`, which only an [adjustment](approval-by-amount.md) can give.
3. `REFUND_ENTRY_WITHOUT_A_REFUND` with a `refundId`: the ledger has the entry in `entryKey`, and payment-service has no refund with that number for that payment. The payer in `ledger` got the money. No code of payment-service deletes a refund, so ask what changed the database, such as a restore to an earlier state. A new refund may have got the number of the lost one for another payment, and it is not the one of the entry. Do not refund the payment again: when the row of the payment went back too, the amount shows as refundable although it was given back.
   Without a `refundId`: an entry takes from a merchant or the fee revenue and gives to a wallet, or has a key like that of a refund, and no refund can have that key. `ledger` holds its lines. Find in money-service what posted it by the key. `POST /money/refund` for the debit of a payment does so under the id of its own request. It is also an adjustment whose command no longer names it, and the finding clears once the command does.
4. `REFUNDS_OVER_THE_PAYMENT`: the refunds in the ledger add up to more than the price or the fee of the payment, or the debit was given back whole beside them. Read the other findings of the payment first, it is mostly the result of one of them.
5. `REFUND_DIFFERS`: the payer, the merchant, the amount, the fee, the currency, the debit, the key of the entry or the side of the payout is not the same. The payer of `ledger` is the one who got the money.
6. `REFUND_EVIDENCE_BROKEN`: the records the ledger has of the refund contradict each other or one is missing, for the reason in `ledger`, see [the contract](../api-contract.md#post-ledgerrefund-records). `NO_COMMAND` for a refund from before 0.18.0 says only that the release of that time did not write the record.

## A payout differs

`PAYOUT_WITHOUT_AN_ENTRY`, `ENTRY_OF_A_PAYOUT_NOT_MADE` and `PAYOUT_DIFFERS` are about the payout of the payment to its merchant. `paymentService` holds the merchant, what was owed, what was kept back for refunds after earlier payouts, what was sent and whether the bank paid, and `ledger` the same of the ledger with whether the payout is confirmed, returned or paid again. 

While such a finding is open and not accepted, the next run of `pay-merchants-by-batch`, within 5 minutes, opens a block of the cause `PAYMENT_CHECK` for the merchant of the payment and for the merchant the ledger names, when that is another one. Every other merchant is paid in the same run. When payment-service has no such payment and the ledger names no merchant, which is a `DISAGREES` of a payment that does not exist, the run stops every merchant. The run after the last such finding of the merchant was cleared or accepted lifts the block, and nobody lifts it by hand. No other kind of finding stops a payout. Decision [0338](../decisions/0338-an-open-finding-about-a-payout-stops-the-payouts-of-its-merchant-from-the-next-run.md).

A payout that is under way is no finding, so these stay until one side changes.

1. `PAYOUT_WITHOUT_AN_ENTRY`: payment-service started and recorded the payout, or says that the bank paid or that the payment is `SETTLED`, and the ledger keeps no payout, or keeps one without the confirmation or the return that payment-service has. The merchant has the money, and the ledger still owes it. Read the payout on the Payouts page and the entries `payout:<id>` and `confirmed:payout:<id>` in the ledger. Do not send the payout again.
2. `ENTRY_OF_A_PAYOUT_NOT_MADE`: the ledger keeps a payout, a confirmation or a return, and payment-service has not started the payout, has no attempt that the bank paid, or settled the payment without sending anything. The ledger says that money left which payment-service did not send. Find in money-service what posted the entry, and ask the bank about the account of the merchant before anything is paid. When `paymentService` is `no payment`, payment-service has no payment with that id at all: the walk of the journal read an entry of a payout that names it. Ask what changed either database, such as a restore of `payment` to an earlier state. The finding clears once the ledger keeps no payout of that id. When `ledger` ends with `confirmed, returned` and `paymentService` with `paid by the bank`, the bank gave the batch of the payment back more than an hour ago and settlement did not record it. Nothing is to be sent. Read `held_by`, `held_at` and `moved_at` in `payout_return_walk` and `return_told_at` in the row of `payout_batch` that `payout_batch_payment` names for the payment: without `return_told_at` settlement did not read the entry, and `held_by` says why, and with it settlement asks the ledger in every run and gets no proof, such as for a payout on hold. The finding clears with the first pass after the batch has its `return_number`. When nothing holds the walk and `return_told_at` stays empty, the ledger went back without a new incarnation, see [the incarnation](payout-control-incarnation.md).
3. `PAYOUT_DIFFERS`: the merchant, what was owed or what was kept back is not the same, the fee both sides keep is not the same, and both values then end with `, fee <fee>`, the ledger counts a second payment of the bank without a confirmed first one, or its own records of the payout contradict each other, and `ledger` then starts with `DISAGREES` and the reason of [the contract](../api-contract.md#post-ledgerpayment-records). When two payments show it at once, compare them with each other.
4. Keep both values and report the payment id. Correct the ledger only through an [adjustment](approval-by-amount.md), and [accept](#accept-a-finding-nothing-can-mend) what nothing can mend.

A payout that payment-service did not start in 0.23.0 or later, and one whose ledger entries change after it agreed, are read again when the walk of the journal reads an entry of the payout. What an instance of 0.22.0 or a pass with an older money-service walked is not, see [the limits](../limitations.md#payment-service).

Before 0.23.0 is started again on a database of 0.24.0, resolve or accept every finding about a payout and wait for the run that lifts the blocks. 0.23.0 pays no merchant a block stops, but it neither opens nor lifts one of the cause `PAYMENT_CHECK`, and its Payout stop page calls it a cause it does not know.

## Accept a finding nothing can mend

An operator accepts a finding whose cause is known and that stays as it is, such as the debit of a failed payment after the money was given back, or a debit an old release recorded without a command. It changes no payment, no entry and no payout. An acceptance of a [finding about a payout](#a-payout-differs) lets the merchant be paid again, so only an operator who also has the role `settlement-manager` or `settlement-admin` sends it, or 403 `FINDING_NEEDS_A_SETTLEMENT_MANAGER`. Any operator withdraws one, which stops the merchant again from the next run. It says that a person looked at exactly these two values, and it takes the finding out of the alert until a pass sees another value.

1. Do not accept a finding whose cause is not known, one with money that still has to be moved or booked, or one that the next pass may clear. After a restore of a database, find out what was lost instead of accepting what the pass finds.
2. Keep the evidence where others find it, such as the issue with the entries of the journal and the id of the adjustment.
3. On the page, read both sides of the finding, give the reason and the evidence and press Accept, which sends the two values as the page shows them. Without the page, send `POST /payment/ledger-findings/<findingId>/accept` with `reasonCode`, `reason`, `reference`, where the evidence is, and `paymentService` and `ledger` exactly as the list showed them. 409 `FINDING_CHANGED` means that a pass saw another value meanwhile: read the finding again and judge it anew. The page reads it again itself and empties the reason, and accepts the new values only after a new reason and a new press. After a lost answer or a 503 the page sends nothing again: read the state and the history of the finding first. A repeat after a lost answer gets 409 `FINDING_ALREADY_ACCEPTED`, and `lastAction` names who accepted it.
4. 409 `FINDING_NOT_ACCEPTABLE` means that the payment was not compared or has not ended, so there is no difference yet. 409 `FINDING_EVIDENCE_CUT` cannot be accepted: what `ledger` shows is cut, and a change behind the cut would not be seen.
5. An acceptance made by mistake is taken back with Withdraw on the page or `POST /payment/ledger-findings/<findingId>/withdraw`, and the alert counts the finding again within a minute. `GET /payment/ledger-findings/<findingId>/actions` keeps both.

The status of the payment is part of what is accepted. A `LEDGER_EVIDENCE_BROKEN` accepted while the payment was `PAID` counts again after its payout, when it is `SETTLED`. Look whether anything else changed and accept it again.

## The ledger went back

`PaymentLedgerWentBack`: a pass has `ledger_went_back` true. It was told 409 `LEDGER_WENT_BACK` or another `incarnation` than the pass before. The alert fires for an hour after the last pass that saw it.

1. Ask who restored, replaced or failed over the database of money-service, or [replaced the incarnation](payout-control-incarnation.md) by hand. When nobody did, treat it as a loss of data until the reason is found.
2. With `walked` true the pass gave up its place, walked and compared everything from the start, and is `INCOMPLETE` for that reason alone. The next one can be `PASS`. Read its findings: a payment whose debit the restore lost shows as `PAYMENT_WITHOUT_A_DEBIT`, and a refund whose entry it lost as `REFUND_WITHOUT_AN_ENTRY`.
3. With `walked` false the walk from the first entry was refused as well, see the next section.

## The old payments are read again

After a pass compared what is new, it reads payments and refunds that an earlier pass compared, for at most 20 minutes and until it is 55 minutes old, in the order of their ids. One time through all of them is a lap, a row of `payment_ledger_lap`. A finding of the lap is a finding like any other, with the same kinds, alerts and steps as above, and one about a payout stops its merchant the same way.

1. `GET /payment/ledger-passes` shows the lap a pass read from, as the lap is now: `lapPaymentsReadTo` of `lapPaymentsUntil`, then `lapRefundsReadTo` of `lapRefundsUntil`, since `lapStartedAt`. `lapEndedAt` says that every payment and refund up to the bounds was read. A pass with a null `lapId` read no old payment.
2. The time of a lap is `lapEndedAt` less `lapStartedAt`. A payment that agreed is read again only that much later. Nothing alerts on it. Compare `lapMovedAt` and the places of two passes to see how many payments an hour are read.
3. `lapHeldBy` says why the lap does not move: money-service is older than 0.23.0 and tells no payout. Upgrade money-service. The new payments are compared meanwhile, without their payouts.
4. A lap does not move either while an instance of payment-service 0.22.0 runs the passes or ends them, and while a pass spends its hour on new payments, as the first ones after an upgrade do. Nothing is skipped: the next pass of 0.23.0 goes on from the place.
5. After [the ledger went back](#the-ledger-went-back) the pass that saw it compares every payment and refund from the first by itself and begins no lap. An open lap keeps its place and goes on with the next pass, so what it reads after the restore is compared with the restored ledger a second time, and what it read before is not read again by the lap until the next one.

## The walk of the journal stopped

`walked` is false and the pass is `INCOMPLETE`. The payments and refunds were compared all the same. `walk_stopped_by` says why.

1. `LEDGER_WENT_BACK`, with `ledger_went_back` true: also a walk from the first entry is refused. The ledger was loaded from a dump into another server. See [how far its ids are](money-migrations.md#the-walk-of-the-new-entries). Until they pass, every pass ends `INCOMPLETE`, `PaymentsNotCheckedAgainstTheLedger` stays, and nobody looks for a debit without a payment or an entry without a refund. Write that down with the incident, and do not lower or raise an id by hand.
2. `wrongly`: a page did not add up, for the reason given, and was thrown away. The next pass asks from the same place. When it comes again, compare the version of money-service and what stands between the two services.
3. A status, a timeout or `did not answer … in a form that is read`: money-service answers about payments and not about entries. One that does not tell `refundEntries` is older than this payment-service: upgrade it, because no page of it says that there are no entries of refunds. A server that only reads, such as a standby, cannot answer a page.

`entries_not_asked` above 0: the entry of a finding could not be asked for again, and the `WARN` of the worker names it with `why`.

## The walk of the journal is held back

`walk_until` is the oldest transaction that was still running on the PostgreSQL server of money-service, in any of its databases, and it did not move since the pass before. The pass ends `INCOMPLETE` although `walked` is true, because the entries behind that transaction were not seen. The payments were compared all the same, and what they showed is kept. Each page uses a transaction id of its own, so the bound of a quiet ledger moves with every pass and only an open transaction holds it. money-service ends its own after 5 minutes, so look for a session of a person or a tool and for a prepared transaction:

```sql
SELECT pid, datname, usename, application_name, state, xact_start, backend_xid
FROM pg_stat_activity WHERE backend_xid IS NOT NULL ORDER BY xact_start LIMIT 10;

SELECT transaction, gid, prepared, owner, database FROM pg_prepared_xacts ORDER BY prepared;
```

Ask its owner to end it. The next pass reads what waited, and no entry is passed over.

## No pass ends whole

1. `result` `INCOMPLETE` with `not_compared` above 0: read the open findings of the kind `NOT_COMPARED`. When `payment_service` says that the payment has a status this build does not know, or a price and a fee that cannot be, that row is the reason. It is looked at again by every pass, the other payments are compared, and no pass ends as `PASS` until it can be read. When `ledger` says that money-service did not answer, the ledger fails for that payment alone while it answers about others. `refunds_not_compared` above 0 and `REFUND_NOT_COMPARED` are the same for refunds.
2. `INCOMPLETE` with `gaveUp`, `gave_up` and no `stop_asked_by_change` in the row of `payment_ledger_pass`: the ledger answered nothing for 30 minutes. Payments up to `compared_to` and refunds up to `refund_compared_to` were compared, and the next pass goes on from there. Check money-service. One of a release before 0.22.0 does not know the questions and answers 404, so upgrade money-service first.
3. A pass that has not ended, with `asks_failed` 8 and a `moved_at` that stands still, waits for the ledger and asks again every minute. The `WARN` of the worker `check-payments-against-the-ledger` holds `why`.
4. `INCOMPLETE` with neither: when `walk_until` equals `walk_from`, [the walk is held back](#the-walk-of-the-journal-is-held-back). Otherwise read [the walk of the journal stopped](#the-walk-of-the-journal-stopped).
5. A pass that has not ended and moves has much to read, as the first ones after an upgrade and one after a restore, which read every entry, every payment and every refund there is. `walk_after` against `walk_until`, `compared_to` against `compare_until`, and `refund_compared_to` against `refund_compare_until` tell how far it is.
6. `INCOMPLETE` with `stopped`, `gave_up` and `stop_asked_by_change` in the row: a pause of the check asked the pass to stop. [`GET /payment/jobs/{name}/changes`](../api-contract.md#get-paymentjobsnamechanges) shows the change `stopAskedByChange` names with the staff member and the reason, and [`GET /payment/jobs/{name}`](../api-contract.md#get-paymentjobsname) says until when no pass starts, seven days at most. [Pause, resume or run a check](scheduled-jobs.md) has the steps. Nothing was lost: the findings, the lists and the lap stay, payouts go on, and the first pass after the pause goes on from `compared_to`, `refund_compared_to` and the place of the walk.
7. No pass started for more than an hour and none is open: read `GET /payment/jobs`. When `states` does not hold `PAUSED`, read the log of the worker `check-payments-against-the-ledger`. A pass starts at the first look after half past the hour, and an hour in which one was open or the check was paused is not made up.
8. `INCOMPLETE` with `startedBy` `STAFF` and `walkUntil` equal to `walkFrom`: the run was asked for before the bound of the journal moved past the one the pass before walked to. It compared what it read, nothing is wrong, and the next pass of the hour can end whole.
9. No row at all: read the log of the worker.

## A payment stays open

The payment is `REQUESTED`, which is no difference. `ledger` tells what became of its debit when the pass looked: `DEBITED` when the answer of the ledger was lost, `NOTHING` when the debit never arrived. The sweep ends such a payment by itself up to five times. After that finish it on the Reviews page, see [Payment](../flow-states.md#payment).

```sql
SELECT finding.payment_id, payment.payment_status, payment.requested_at, payment.sweep_attempts, finding.ledger
FROM payment_ledger_finding finding JOIN payment USING (payment_id)
WHERE finding.kind = 'STILL_OPEN' AND finding.cleared_at IS NULL ORDER BY payment.requested_at LIMIT 50;
```

## A refund stays open

The refund is `REQUESTED` or `AWAITING_APPROVAL` a day after its request, which is no difference. `ledger` is `NOTHING`, or `REFUNDED` for a `REQUESTED` refund whose answer was lost and that the sweep ends. The other alerts of [refund controls](refund-controls.md) name what each status waits for.

```sql
SELECT finding.refund_id, finding.payment_id, refund.refund_status, refund.requested_at, refund.ledger_attempts, finding.ledger
FROM payment_ledger_finding finding JOIN refund USING (refund_id)
WHERE finding.kind = 'REFUND_STILL_OPEN' AND finding.cleared_at IS NULL ORDER BY refund.requested_at LIMIT 50;
```
