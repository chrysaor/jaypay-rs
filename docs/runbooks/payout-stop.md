# Payout stop

A stop keeps new payouts from starting: no payout entry is recorded in the ledger and nothing is sent to the bank for a payment that a stop covers. It never touches a payout that the bank already holds, which goes on to its answer, and payments and top-ups go on. Money that leaves fails closed, so a stop that cannot be read counts as a stop.

## Who holds the stops

money-service, by its payout control, decision [0174](../decisions/archive/0.21.0/0174-a-new-payout-entry-reads-one-control-row-and-a-block-of-the-payouts-has-one-cause.md). payment-service follows that control only while its row `payout_authority` is `MONEY`. In every other state, a database that has adopted no control yet, one that was not handed over or one in the middle of a handover, it starts no payout and refuses every stop and lift, see [the control is not read](#the-control-is-not-read). The state moves only forward, decision [0175](../decisions/archive/0.21.0/0175-the-stops-of-the-payouts-are-handed-to-money-service-once-and-never-back.md). `jaypay_settlement_payout_authority{state}` is 1 for the state each instance of payment-service last read.

## The payout control

money-service keeps one control row and one block for each cause of each scope, see [Blocks of the payouts](../flow-states.md#blocks-of-the-payouts). payment-service reads the control before every run and every action that starts a payout, and money-service reads it again in the transaction of each new payout entry, so a block holds also when payment-service read an older control.

### Read what is open

The Payout stop page lists every open block, of every merchant and of one merchant, with its cause, and says in one line whether new payouts start, and what holds them when they do not. It reads the control again every 15 seconds. `GET /settlement/payout-stop` answers the same in `control.blocks`, with `control.incarnation` and `control.revision`, `newPayoutsStart` and `newPayoutsHeldBy`.

| Cause | Who opened it | Who lifts it |
| --- | --- | --- |
| `STAFF` | A settlement manager, for every merchant or for one | A settlement manager, on the page |
| `LEDGER` | A reconciliation of the ledger that found a mismatch, for every merchant | A reconciliation of the ledger that passes, which a settlement manager asks for on the page |
| `EVIDENCE_GAP` | A scheduled reconciliation of the ledger that did not complete, opened by an instance of 0.23.0 only, for every merchant | The next reconciliation that completes. No person lifts it |
| `PAYMENT_CHECK` | A run that pays the merchants and read an open finding about a payout of the [check of the payments](payments-against-the-ledger.md#a-payout-differs), for the merchants the finding names, or for every merchant when it names none | The next run after no such finding is open. No person lifts it |

Blocks of different causes are open side by side, and lifting one leaves the others. New payouts start for a merchant only when no block of every merchant and no block of that merchant is open and the last completed read of the ledger is not older than it may be. The last is no block, no fault and nothing to lift. It is how the page looks whenever nobody was paid for a few minutes, because the ledger is read every 30 minutes and before the merchants are paid. `newPayoutsHeldBy` is `EVIDENCE_TOO_OLD` then, and the page says that new payouts start once the ledger is read again, which the run that pays the merchants asks for when it has money to send.

A payment of a merchant that a block holds waits as `MERCHANT_PAYOUTS_STOPPED` on the Unpaid payments page and in `jaypay_settlement_unpaid_payments`. payment-service shows that reason from the blocks it kept at its last read of the control, in `payout_block_read`, so the reason follows a stop or a lift by up to one run of `pay-merchants-by-batch`. That copy only names the reason: what decides is the control of money-service.

### Stop

1. Open the Payout stop page as a settlement manager in finance or risk.
2. Stop every payout, or enter the merchant, with a reason code, a reason and the reference of the ticket.
3. When the page says that the command was not answered, press the button that sends the same command again. It carries the same `commandKey`, so money-service opens one block however often it arrives. Do not fill the form in again for the same stop: a new form is a new command.

### Lift a stop of staff

1. Read the block on the page and why it was opened.
2. Lift it with a reason code, a reason and a reference. The page sends the `blockId` and the `incarnation` and `revision` it showed.
3. 409 `PAYOUT_CONTROL_REFUSED` with `answeredError` `STALE_EVIDENCE` says that the control changed after the page read it: another block was opened or lifted, or a reconciliation ended. The page reads again. Look at what changed, then lift again.

### Lift a block of the ledger

1. Find and fix the mismatch as [the reconciliation of the ledger](ledger-reconciliation.md) says. A ledger that reconciles again does not lift the block by itself.
2. Press "Lift by reconciliation" on the block. money-service reads the ledger again and lifts the block only when that read passes clean and nothing changed the control meanwhile.
3. A read that finds the mismatch again keeps the block and answers what it found. A read that has not ended answers `PAYOUT_LIFT_NOT_ENDED`, and the same command sent again reads its answer.

### An evidence gap

0.24.0 opens none: a reconciliation that did not complete closes nothing. One that an instance of 0.23.0 opened stays until it is closed. No button lifts it. Follow [the reconciliation of the ledger](ledger-reconciliation.md) until a run completes, which closes the gap whatever it finds, and opens the block of the ledger instead when it finds a mismatch. A run that pays the merchants asks for no reading while a block of every merchant is open, so the gap would stay until the next half hour. [Ask for a run](ledger-reconciliation.md#ask-for-a-run) with `freshness=strict` to close it now. No alert names a gap, only `SettlementPayoutsStopped`.

### A difference of a payout

No button lifts it. The reference of the block names the finding, `payment-ledger-finding-<id>`. Resolve or accept it on the Payment ledger check page of the admin console, see [a payout differs](payments-against-the-ledger.md#a-payout-differs), and the next run, within 5 minutes, lifts the block. A stop of staff for the same merchant stays open beside it. Every other merchant is paid meanwhile, unless the block is of every merchant.

### The control is not read

The page says that the payout control was not read and shows no list: do not take it for "nothing is stopped". payment-service starts no new payout while money-service does not answer `GET /ledger/payout-control`, answers a control it does not enforce, or answers another `incarnation` than the one it adopted, and while its own `payout_authority` is not `MONEY`. A lift and the actions that start a payout then answer 503 `PAYOUT_CONTROL_NOT_READ`. A stop answers it only while `payout_authority` is not `MONEY` or money-service does not answer the stop, so payouts can be stopped although the control is not read. Asking the bank about a payout that was sent still works. A run then ends as `CONTROL_UNREAD`, and `jaypay_settlement_payouts_stopped` is 1.

1. Check that money-service runs and answers. The next run reads again by itself.
2. When money-service answers and the page still does not read the control, compare `incarnation` of `GET /ledger/payout-control` with `activation.incarnation` of `GET /settlement/payout-authority`. When they differ, the database of money-service was restored: follow [a payout control after a recovery](payout-control-incarnation.md), which stops every payout here before it adopts the new incarnation.
3. When `authority` of `GET /settlement/payout-authority` is `LEGACY` or `CUTOVER`, the log of payment-service names at `ERROR` what keeps the control from being adopted. Follow [the states](../flow-states.md#settlement-and-payout) for it. An instance of 0.21.0 that ran beside this release can have written it: this release does not start again on that database until [the handover](payout-authority-cutover.md) ended with 0.21.0.

### Alerts

| Alert | What it says here |
| --- | --- |
| `SettlementPayoutsStopped` | A block of every merchant is open, or the control was not read. The page names which |
| `PayoutsBlockedByTheLedger` | A block of the cause `LEDGER` is open |
| `PayoutEvidenceGettingOld` | New payout entries are refused for more than 10 minutes because the last completed reading of the ledger is too old, although the run that sends them asks for one first. Follow [the reconciliation of the ledger](ledger-reconciliation.md) |
| `PayoutControlNotRead` | money-service could not read its control row for a new payout entry |
| `PayoutAuthorityWithoutEnforcement` | payment-service handed over and money-service does not enforce |

### Who stopped and lifted what

The page shows what is open. The blocks that were closed, with each command and each run that opened, observed or lifted them, are read from the database of money-service:

```sql
SELECT block.block_id, block.scope, block.merchant_id, block.cause, block.opened_at, block.closed_at,
       event.kind, event.occurred_at, event.revision, event.run_id,
       command.staff, command.reason_code, command.reason, command.reference
FROM payout_block block
JOIN payout_block_event event USING (block_id)
LEFT JOIN payout_control_command command USING (command_key)
WHERE block.closed_at IS NOT NULL
ORDER BY block.block_id DESC, event.event_id
LIMIT 200;
```

The stops of before the handover stay in `payout_stop` of payment-service. Nothing reads them to decide a payout and nothing writes them.

## The unpaid payments and the actions on a payout

- Every 30 seconds payment-service reads the paid payments that are not paid out and serves three gauges for each reason, `jaypay_settlement_unpaid_payments{reason}`, how many wait, and `jaypay_settlement_oldest_unpaid_payment_age_seconds{reason}`, how long the oldest has waited since it was paid, and `jaypay_settlement_most_overdue_payout_seconds{reason}`, how long ago the payout most past due was due, each 0 when there is none. A payout is due at 09:00 of its payout day, the banking day after the payment in `BUSINESS_TIME_ZONE`, and at once when the holidays of that year are not listed. A read that fails keeps the values of the read before. The reasons are those of [`GET /settlement/unpaid-payments`](../api-contract.md#get-settlementunpaid-payments), and a payment has one of them. `PaidPaymentNotPaidOut` fires for a reason other than `MERCHANT_SWITCHED_OFF` with a payout more than an hour past due, because switching a merchant off is a choice of a person, applying is one of the merchant, and the Unpaid payments page of the settlement site lists it, and `PaymentDebitDoesNotMatchTheLedger` fires at once while a payment waits for one of the four `PAYMENT_DEBIT_` reasons, because the next run gets the same refusal, see decision [0063](../decisions/archive/0.14.0/0063-a-payout-whose-payment-debit-the-ledger-does-not-hold-is-refused.md).
- Four alerts compare an age with a fixed hour in `alerts.yml` and are not set from `REVIEW_SECONDS`: `PaidPaymentNotPaidOut`, `MerchantMismatchUnresolved`, `BankTransferNotConfirmed` and `RechargeHeldInSuspense`. A review time decides what a service does, when a remittance reaches a list that asks a person to close it. These four change nothing in a service: the gauge serves the age of a wait that the service already keeps in its tables, a payout past due, an open mismatch or an amount in a clearing account, and the hour is how long a normal wait may last before someone is paged. A test that wants to see those waits sooner reads the age gauges, which do not depend on the hour.
- [`GET /settlement/unpaid-payments`](../api-contract.md#get-settlementunpaid-payments) lists the `PAID` payments by `requestedAt` and then `paymentId`. It reads the partial index `payment_paid`, which holds only the `PAID` rows. [`GET /settlement/payouts?status=<status>`](../api-contract.md#get-settlementpayouts) lists the payouts of one status, the batches first and then the payouts the old sender left, and answers 400 `PAYOUT_STATUS_UNKNOWN` to another status. The settlement site routes both for a settlement operator in finance or merchant operations and shows them on the Unpaid payments and Payouts pages.
- No action acts on a payout since 0.23.0, and one acts on a paid payment, decision [0323](../decisions/archive/0.23.0/0323-the-sender-of-one-payout-for-each-payment-is-deleted.md). The six on a payout, ask again, new attempt, the two acknowledgements and the two closes, went with the sender of one payout for each payment: a payout it left is a record that [every start found ended](old-payouts-before-0-23-0.md), and a batch is held, released and closed on the Payout batches page, see [held batches](payouts-by-batch.md#held-batches). A payment the ledger refused is asked for again by the next run without a person, except one held with `ENTRY_NOT_POSTABLE`. [`POST /settlement/unpaid-payments/{paymentId}/settle-again`](../api-contract.md#post-settlementunpaid-paymentspaymentidsettle-again), the action `SETTLE_AGAIN` of a settlement manager, clears a hold of the ledger, `LEDGER_REFUSED`, one of the four `PAYMENT_DEBIT_` reasons or `ENTRY_NOT_POSTABLE`, once its cause is fixed. It sends nothing to the bank and records nothing in the ledger: the next run quotes the payment again, and the payment stays `PAID` until its batch moved. It answers the payment, 409 `PAYMENT_NOT_HELD_BY_THE_LEDGER` for a payment without such a hold or of a merchant that is switched off, was not admitted or is held by the reconciliation of each merchant, 409 `PAYOUTS_STOPPED` while a payout stop is in force or the ledger does not reconcile, 503 `PAYOUT_CONTROL_NOT_READ` while the payout control was not read, 503 `LEDGER_NOT_READ` when the reconciliation cannot be read, and 403 `STAFF_NOT_NAMED`, 400 `REVIEW_REASON_REQUIRED` and 400 `REVIEW_REASON_CODE_UNKNOWN` as the other reviews do. The rows these actions wrote stay in `review_action`, which cannot be changed or deleted, and their approvals in the approval ledger, see [Approval of an action on money](approval-by-amount.md).
- The gauge `jaypay_payment_sweeps_given_up` counts the payments that are still `REQUESTED` after the sweep tried them 5 times, which it no longer tries. payment-service sets it after every sweep, and `PaymentWaitsForAPerson` fires while it is not 0. A repeat of the request still finishes such a payment, and the gauge falls.
