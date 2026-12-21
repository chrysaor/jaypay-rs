# Payout stop

A stop keeps new payouts from starting: no payout entry is recorded in the ledger and nothing is sent to the bank for a payment that a stop covers. It never touches a payout that the bank already holds, which goes on to its answer, and payments and top-ups go on. Money that leaves fails closed, so a stop that cannot be read counts as a stop.

## Who holds the stops

One row, `payout_authority` of payment-service, says which service decides, and `authority` of `GET /settlement/payout-stop` and the Payout stop page of the settlement site show it. Decision [0175](../decisions/archive/0.21.0/0175-the-stops-of-the-payouts-are-handed-to-money-service-once-and-never-back.md) says why.

| `authority` | Who decides | Where to read on |
| --- | --- | --- |
| `LEGACY` | payment-service, by the rows of `payout_stop` | [Before the handover](#before-the-handover-legacy) |
| `CUTOVER` | Nobody starts a payout. A settlement admin is handing the stops over | [During the handover](#during-the-handover-cutover) and [the handover of the payout authority](payout-authority-cutover.md) |
| `MONEY` | money-service, by its payout control, decision [0174](../decisions/archive/0.21.0/0174-a-new-payout-entry-reads-one-control-row-and-a-block-of-the-payouts-has-one-cause.md) | [After the handover](#after-the-handover-money) |

The state moves only forward. `jaypay_settlement_payout_authority{state}` is 1 for the state each instance of payment-service last read.

## After the handover, `MONEY`

money-service keeps one control row and one block for each cause of each scope, see [Blocks of the payouts](../flow-states.md#blocks-of-the-payouts). payment-service reads the control before every run and every action that starts a payout, and money-service reads it again in the transaction of each new payout entry, so a block holds also when payment-service read an older control.

### Read what is open

The Payout stop page lists every open block, of every merchant and of one merchant, with its cause, and says in one line whether new payouts start, and what holds them when they do not. It reads the control again every 15 seconds. `GET /settlement/payout-stop` answers the same in `control.blocks`, with `control.incarnation` and `control.revision`, `newPayoutsStart` and `newPayoutsHeldBy`.

| Cause | Who opened it | Who lifts it |
| --- | --- | --- |
| `STAFF` | A settlement manager, for every merchant or for one | A settlement manager, on the page |
| `LEDGER` | A reconciliation of the ledger that found a mismatch, for every merchant | A reconciliation of the ledger that passes, which a settlement manager asks for on the page |
| `EVIDENCE_GAP` | A scheduled reconciliation of the ledger that did not complete, for every merchant | The next reconciliation that completes. No person lifts it |

Blocks of different causes are open side by side, and lifting one leaves the others. New payouts start for a merchant only when no block of every merchant and no block of that merchant is open, no scheduled reconciliation is past its deadline and the last completed read of the ledger is not older than it may be. The last two are no block and are not lifted: the page names them as `RUN_PAST_ITS_DEADLINE` and `EVIDENCE_TOO_OLD`, and they end when a reconciliation completes.

A payment of a merchant that a block holds waits as `MERCHANT_PAYOUTS_STOPPED` on the Unpaid payments page and in `jaypay_settlement_unpaid_payments`. payment-service shows that reason from the blocks it kept at its last read of the control, in `payout_block_read`, so the reason follows a stop or a lift by up to one settlement run. That copy only names the reason: what decides is the control of money-service.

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

No button lifts it. Follow [the reconciliation of the ledger](ledger-reconciliation.md) until a scheduled run completes, which closes the gap whatever it finds, and opens the block of the ledger instead when it finds a mismatch. `PayoutEvidenceGapOpen` fires once a gap is older than 5 minutes.

### The control is not read

The page says that the payout control was not read and shows no list: do not take it for "nothing is stopped". payment-service starts no new payout while money-service does not answer `GET /ledger/payout-control`, answers a control it does not enforce, or answers another `incarnation` than the one of the handover. A run then ends as `CONTROL_UNREAD`, and `jaypay_settlement_payouts_stopped` is 1.

1. Check that money-service runs and answers. The next run reads again by itself.
2. When money-service answers and the page still does not read the control, compare `incarnation` of `GET /ledger/payout-control` with `activation.incarnation` of `GET /settlement/payout-authority`. When they differ, the database of money-service was restored: follow [a payout control after a recovery](payout-control-incarnation.md).

### Alerts

| Alert | What it says here |
| --- | --- |
| `SettlementPayoutsStopped` | A block of every merchant is open, or the control was not read. The page names which |
| `PayoutsBlockedByTheLedger` | A block of the cause `LEDGER` is open |
| `PayoutEvidenceGapOpen`, `PayoutEvidenceGettingOld`, `PayoutReconciliationPastItsDeadline` | The reconciliation of the ledger does not complete in time, and new payout entries are refused or will be |
| `PayoutControlNotRead` | money-service could not read its control row for a new payout entry |
| `PayoutAuthorityWithoutEnforcement` | payment-service handed over and money-service does not enforce |
| `PayoutAuthorityReadDifferently` | Instances of payment-service disagree about `authority` |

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

The stops of before the handover stay in `payout_stop` of payment-service, which nothing changes after it.

## During the handover, `CUTOVER`

The page shows a band that says the stops are being handed over, and no button. Nothing new of a payout starts, a run starts nothing, and a stop, a lift and the actions that start a payout answer 409 `PAYOUT_AUTHORITY_IN_CUTOVER`. Asking the bank about a payout that was sent still works. Only a settlement admin ends this state, see [the handover of the payout authority](payout-authority-cutover.md). `PayoutAuthorityInHandoverTooLong` fires after 30 minutes.

## Before the handover, `LEGACY`

Money that leaves fails closed. A run that cannot read the reconciliation pays nothing out in that run and stores nothing, so payouts go on once money-service answers again. A run that finds the ledger off stores a row in `payout_stop` with `reason`, `stopped_at` and the cause `LEDGER_DOES_NOT_RECONCILE`, and pays nothing out until a settlement manager lifts the stop, even after the ledger reconciles again. Payments and top-ups go on while payouts are stopped. A lift fills `lifted_by`, `lift_reason`, `lift_reason_code`, `lift_reference` and `lifted_at` of that row in one `UPDATE ... WHERE lifted_at IS NULL`, and no row is deleted, so the table keeps every stop and every lift. The next run after the lift reads the reconciliation again and stops again when the ledger is still off. A partial unique index keeps at most one stop in force, and runs that stop at once store it through `INSERT ... ON CONFLICT DO NOTHING`, so they store one row. A check constraint keeps the three lift columns empty together, or filled together with a name and a reason that are not blank. Decision [0056](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/0056-payout-stop-on-an-unreconciled-ledger.md).

A settlement manager also stops the payouts by hand, every payout or those of one merchant, with a reason code, a reason and an optional reference. The stop is a row of the same table with the cause `STAFF`, `stopped_by`, `reason_code`, `reference` and `merchant_id`, null for every payout, stored in the transaction of the change. A check constraint requires the name and the reason code of a stop by a person and keeps them empty on a stop of the reconciliation, and a partial unique index keeps at most one stop in force for every payout and one for each merchant. A trigger refuses to delete a row and to change one except to fill its lift once. A stop of every payout holds every payout as a stop of the reconciliation does. A stop of one merchant holds only its payments, which wait with the reason `MERCHANT_PAYOUTS_STOPPED`, and its payouts answer 409 to new-attempt and settle-again as a merchant held by the reconciliation does. Neither a reconciliation of the ledger nor a reconciliation of the merchant lifts a stop, so only a settlement manager ends one.

- `GET /settlement/payout-stop` answers `{"stopId":…,"stopped":<true|false>,"reason":…,"stoppedAt":…,"liftedBy":…,"liftReason":…,"liftReasonCode":…,"liftReference":…,"liftedAt":…,"cause":…,"merchantId":…,"stoppedBy":…,"reasonCode":…,"reference":…}` from the newest stop of every payout, with `stopped` true while it is in force, and `stopId` and all other fields null when there has never been a stop. The settlement site routes it for a settlement viewer in finance or risk and shows it on the Payout stop page.
- `POST /settlement/payout-stop` takes `{"reasonCode":…,"reason":…,"reference":…,"merchantId":…}`, with `reference` and `merchantId` optional, stops every payout or those of the merchant and answers the stop. It answers 403 `STAFF_NOT_NAMED`, 400 `REVIEW_REASON_REQUIRED`, `REVIEW_REASON_CODE_UNKNOWN` and `INVALID_MERCHANT_ID`, and 409 `PAYOUTS_ALREADY_STOPPED` while a stop of the same scope is in force, which a lift ends first. The settlement site routes it only for a settlement manager in finance or risk.
- `GET /settlement/payout-stop/merchants` lists the stops of one merchant in force, each in the form of `GET /settlement/payout-stop`. The settlement site routes it for a settlement viewer in finance or risk.
- `POST /settlement/payout-stop/lift` takes `{"reasonCode":"SYSTEM_FAULT|CONFIRMED_WITH_THE_OTHER_SIDE|CUSTOMER_REQUEST|OTHER","reason":"<1 to 1000 characters>","reference":"<up to 200 characters>","merchantId":…}`, with `merchantId` to lift the stop of that merchant, and answers with the lifted stop. It reads the reason with the same reader as a stop and every other action of staff in money-service, payment-service and remittance-service, so a reason that is missing, blank or longer answers 400 `REVIEW_REASON_REQUIRED`, an unknown `reasonCode` 400 `REVIEW_REASON_CODE_UNKNOWN`, and a request without the `X-JayPay-Staff` header 403 `STAFF_NOT_NAMED`. The staff member who lifts it is that header, which the gateway fills from `preferred_username` of the staff token. The code and the reference go to `lift_reason_code` and `lift_reference` of the row, which a lift of an earlier release leaves empty, and a lift while no stop of that scope is in force answers 409 `PAYOUTS_NOT_STOPPED`. The settlement site routes it only for a settlement manager in finance or risk.
- The gauge `jaypay_settlement_payouts_stopped` is 1 while a stop of every payout is in force, whatever its cause, and 0 otherwise. A stop of one merchant shows in `jaypay_settlement_unpaid_payments{reason="MERCHANT_PAYOUTS_STOPPED"}` instead. payment-service sets it each time it reads the newest stop, at every settlement run and every `GET /settlement/payout-stop`, and when it stores or lifts a stop, so a scrape can show a value up to 30 seconds old. The alert `SettlementPayoutsStopped` in `infra/docker/prometheus/alerts.yml` fires while it is 1.

## The unpaid payments and the actions on a payout, in every state

- After every run payment-service reads the paid payments that are not paid out and serves two gauges for each reason, `jaypay_settlement_unpaid_payments{reason}`, how many wait, and `jaypay_settlement_oldest_unpaid_payment_age_seconds{reason}`, how long the oldest has waited since it was paid, 0 when none waits. A read that fails keeps the values of the read before. The reasons are `MERCHANT_SWITCHED_OFF`, `MERCHANT_PAYOUTS_STOPPED`, a settlement manager stopped the payouts of the merchant, `MERCHANT_NOT_RECONCILED`, the payments of the merchant do not reconcile, `NO_BANK_ACCOUNT`, `BANK_ACCOUNT_NOT_VALID`, the bank account of the merchant is not valid, `LEDGER_REFUSED`, the four refusals of the ledger that name the debit of the payment, `PAYMENT_DEBIT_NOT_IN_LEDGER`, `PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT`, `PAYMENT_DEBIT_OF_ANOTHER_AMOUNT` and `PAYMENT_DEBIT_OF_ANOTHER_FEE`, `PAYOUT_UNCONFIRMED`, `PAYOUT_PROCESSING`, `PAYOUT_NEEDS_REVIEW`, `PAYOUT_NOT_SENT`, the bank never received the last attempt or a person closed it as not paid and the next run sends a new one, `PAYOUT_REFUSED`, `PAYOUT_CLOSED_BUT_PAID`, the bank paid the last attempt after a person closed it as not paid without the bank and the payment is not settled yet, `PAYOUT_NOT_SETTLED`, the money moved and the ledger has not confirmed it or the payment is not stored as settled, `NOT_TRIED`, no run got to it, which is the reason of every payment that came in while the payouts are stopped, `REFUND_IN_PROGRESS`, a refund of it or a refund after a payout of its merchant waits for the ledger or for a wallet, and `MERCHANT_BALANCE_NEGATIVE`, its merchant owes more for refunds after its payouts than its payouts not started are worth. A payment has one reason: the merchant switched off first, then a merchant whose payouts a person stopped, then a merchant held by the reconciliation, then a refund in progress, then a negative balance, then an open last payout, then a payout whose money moved, then the hold, then the rest of the states of its last payout. `PaidPaymentNotPaidOut` fires for a reason other than `MERCHANT_SWITCHED_OFF` whose oldest payment has waited more than an hour, because switching a merchant off is a choice of a person and the Unpaid payments page of the settlement site lists it, and `PaymentDebitDoesNotMatchTheLedger` fires at once while a payment waits for one of the four `PAYMENT_DEBIT_` reasons, because the next run gets the same refusal, see decision [0063](../decisions/archive/0.14.0/0063-a-payout-whose-payment-debit-the-ledger-does-not-hold-is-refused.md).
- The gauge `jaypay_settlement_payouts_to_handle{situation}` counts, after every run and every read of the list, the payouts a person has to see: `CLOSED_BUT_PAID`, those not acknowledged yet, `PROCESSING_OVERDUE`, last attempts `PROCESSING` for longer than `PAYOUT_PROCESSING_ALERT_SECONDS`, `NEEDS_REVIEW`, and `PAID_DESPITE_REFUSAL`, those not acknowledged yet. `PayoutClosedButPaid`, `PayoutProcessingOverdue`, `PayoutNeedsReview` and `PayoutPaidDespiteRefusal` fire while their count is above 0. `PAYOUT_PROCESSING_ALERT_SECONDS` and `PAYOUT_UNANSWERED_REVIEW_SECONDS` take a whole number of seconds from 1 to 604800 and default to 3600, and payment-service does not start with another value.
- Four alerts compare an age with a fixed hour in `alerts.yml` and are not set from `REVIEW_SECONDS` with the review times above: `PaidPaymentNotPaidOut`, `MerchantMismatchUnresolved`, `BankTransferNotConfirmed` and `RechargeHeldInSuspense`. A review time decides what a service does, when a payout turns `NEEDS_REVIEW` or reaches a list that asks a person to close it. These four change nothing in a service: the gauge serves the age of a wait that the service already keeps in its tables, an unpaid payment, an open mismatch or an amount in a clearing account, and the hour is how long a normal wait may last before someone is paged. A test that wants to see those waits sooner reads the age gauges, which do not depend on the hour.
- `GET /settlement/unpaid-payments` lists every `PAID` payment by `paymentId`, each with `paymentId`, `requestId`, `franchiseId`, `amount`, the payout, `reason`, `paidAt`, `waitingSeconds` and `payoutId` and `payoutStatus` of its last payout, null when none was sent. It reads the partial index `payment_paid`, which holds only the `PAID` rows. `GET /settlement/payouts?status=<status>` lists the payouts of one of the ten states, newest first and 50 a page with `size` and `before`, or the newest 200 as a list when it is sent neither, `UNCONFIRMED`, `PROCESSING`, `PAID`, `NOT_SENT`, `REFUSED`, `PAID_DESPITE_REFUSAL`, `NEEDS_REVIEW`, `CLOSED_AS_PAID`, `CLOSED_AS_NOT_PAID` and `CLOSED_BUT_PAID`, through the index `payout_status_and_id`, each with `payoutId`, `requestId`, `paymentId`, `attempt`, `merchantId`, `amount`, `bankName`, `bankAccountNumber`, `payoutStatus`, `refusalCode`, `refusalMessage`, `paymentStatus`, `lastAttempt`, `requestedAt`, `answeredAt`, `acknowledgedAt`, `outcome`, how a person closed it as not paid, `BANK_VOIDED`, `BANK_SAID_NOT_PAID` or `CLOSED_WITHOUT_THE_BANK`, null for any other payout, and `waitingSeconds`, and answers 400 `PAYOUT_STATUS_UNKNOWN` to another status. The settlement site routes both for a settlement operator in finance or merchant operations and shows them on the Unpaid payments and Payouts pages.
- Six actions act on a payout or a paid payment. Each reads `reasonCode`, `reason` and an optional `reference` and names the staff member as the retry of a payment review does, writes a row to `review_action` with `payment_id`, `payout_id`, the action and the state before it in the transaction of the change, and answers the payout or the payment as it is afterwards. The settlement site routes them for a settlement manager in finance or merchant operations, and the Payouts and Unpaid payments pages show each on the rows it fits.
  - `POST /settlement/payouts/{payoutId}/ask-again`, the action `ASK_BANK_AGAIN`, asks the bank about an open last attempt of a `PAID` payment without sending it, and does what a run does with the answer. It writes its row before it asks. It asks while a payout stop is in force or the ledger does not reconcile too, because an inquiry sends nothing.
  - `POST /settlement/payouts/{payoutId}/new-attempt`, the action `NEW_ATTEMPT`, stores attempt n+1 to the account of a `REFUSED` last attempt under a new request id, writes its row in the same transaction and sends it. A second call finds the refused attempt no longer last and answers 409, so a refused payout is followed by one new attempt.
  - `POST /settlement/payouts/{payoutId}/acknowledge`, the action `ACKNOWLEDGE`, sets `acknowledged_at` of a `PAID_DESPITE_REFUSAL` payout once, which takes it out of `PayoutPaidDespiteRefusal`.
  - `POST /settlement/payouts/{payoutId}/acknowledge-closed-but-paid`, the action `ACKNOWLEDGE_CLOSED_BUT_PAID`, sets `acknowledged_at` of a `CLOSED_BUT_PAID` payout once with the evidence in `reference`, which it requires and answers 400 `REVIEW_REFERENCE_REQUIRED` without. It takes the payout out of `PayoutClosedButPaid`, and for a payment paid twice the next reconciliation counts one payout and releases the merchant. It changes no money.
  - `POST /settlement/payouts/{payoutId}/close-as-paid` and `/close-as-not-paid`, the actions `CLOSE_AS_PAID` and `CLOSE_AS_NOT_PAID`, close a `NEEDS_REVIEW` last attempt with the evidence in its reference. Each asks the bank once more first: when the bank answers, its answer is stored and handled as a run does and the close answers 409 `BANK_ANSWERED`. A close as not paid then calls `POST /banking/firmbanking/void`, which asks the bank to cancel the transfer, and `POST /banking/firmbanking/close-as-not-paid` when the bank does not answer the cancel, so that banking-service never sends it again. A cancel that finds the money moved stores the answer of the bank and answers 409 `BANK_ANSWERED`, and a cancel banking-service cannot make answers 503 `TRANSFER_NOT_CANCELLED` and closes nothing. A close as paid confirms the payout in the ledger and settles the payment. After a close as not paid the next run sends a new attempt when the bank cancelled the transfer or said it failed. After a close without the bank no new attempt is sent until the bank answers that it did not pay, and the payment waits with the reason `PAYOUT_CLOSED_WITHOUT_THE_BANK`. The row of a close as not paid keeps in `outcome`, and the answer in `outcome`, `BANK_VOIDED` when the bank cancelled the transfer, `BANK_SAID_NOT_PAID` when the cancel found it failed, and `CLOSED_WITHOUT_THE_BANK` when banking-service closed it without the bank, which every run then asks the bank about, see step 1.
  - A close requires the reference and answers 400 `REVIEW_REFERENCE_REQUIRED` without it. Above the amounts of decision [0077](../decisions/archive/0.15.0/0077-actions-on-money-without-the-bank-wait-for-approval-by-amount.md) it answers 202 with the approval request instead of closing, and the close runs once the approvals are given, see [Approval of an action on money](approval-by-amount.md). `GET /settlement/approvals` and `POST /settlement/approvals/{approvalId}/approve`, `/approve-as-admin`, `/refuse` and `/cancel` list and decide them.
  - `POST /settlement/unpaid-payments/{paymentId}/settle-again`, the action `SETTLE_AGAIN`, clears a hold of the ledger, `LEDGER_REFUSED` or one of the four `PAYMENT_DEBIT_` reasons, once its cause is fixed, and settles the payment at once as a run does. It answers the payment, and 409 `PAYMENT_NOT_HELD_BY_THE_LEDGER` for a payment without such a hold or of a merchant held by the reconciliation of each merchant.
  - They answer 403 `STAFF_NOT_NAMED`, 400 `REVIEW_REASON_REQUIRED` and 400 `REVIEW_REASON_CODE_UNKNOWN` as the other reviews do, 409 `PAYOUT_NOT_WAITING` when the payout is not in the state the action takes, is not the last attempt of its payment, its payment is not `PAID` or its merchant is switched off, or, for new-attempt, its merchant is held by the reconciliation of each merchant, and, for new-attempt and settle-again, which send to the bank or record in the ledger, 409 `PAYOUTS_STOPPED` while a payout stop is in force or the ledger does not reconcile, which stores the stop as a run does, and 503 `LEDGER_NOT_READ` when the reconciliation cannot be read. The rows of `review_action` cannot be changed or deleted. Decision [0067](../decisions/archive/0.14.0/0067-every-situation-of-a-payout-has-a-state-and-its-handling.md) replaces what [0058](../decisions/archive/0.14.0/0058-a-paid-payment-that-is-not-paid-out-is-listed-with-its-reason-and-a-payout-is-only-asked-again.md) left out.
- The gauge `jaypay_payment_sweeps_given_up` counts the payments that are still `REQUESTED` after the sweep tried them 5 times, which it no longer tries. payment-service sets it after every sweep, and `PaymentSweepGaveUp` fires while it is not 0. A repeat of the request still finishes such a payment, and the gauge falls.
