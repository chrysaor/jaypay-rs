# Every state of every money flow

JayPay moves money, so no state may remain that nobody can trace: whatever was not processed has a row in a database that says so and a way for a person to see it. This page walks each flow that moves money, state by state, and answers five questions for each state that is not final:

1. Which row says the flow is in this state?
2. What moves it on?
3. When the automatic recovery gives up, which alert says so and which page lists it?
4. What can a person do, and what record does that leave?
5. What is missing?

The last column names a gap or says none. The gaps are collected at the end, each with its issue or the note that it has none yet. The page was written by reading the source and [services.md](services.md) on 2026-12-06 ([#236](https://github.com/chrysaor/jaypay-rs/issues/236)). No state was reached on a running stack for it. The guarantees of each message are in [message-guarantees.md](message-guarantees.md).

## Top-up through the saga

money-service, `POST /money/increase-eda`. The truth is `wallet_change`, `durably_saga` and the ledger.

| State | Row | What moves it on | When recovery gives up | What a person can do | Missing |
| --- | --- | --- | --- | --- | --- |
| Running | `wallet_change.status = 0`, a row of `durably_saga`, a row of `durably_outbox` for the call that waits | The answer of membership-service or banking-service. A call without an answer is sent again without an end. A deadline of 60 seconds in `durably_deadline` ends the top-up as failed | `OutboxMessageWaits` after 5 minutes, `DeadlineOverdue` after 5 minutes, `DeadlineFailed` when the deadline used its attempts | Nothing | A deadline that failed never runs again, and no page lists it or runs it again. The top-up then stays running. Gap 1 |
| Rollback not confirmed, still asked | `wallet_change.status` is `ROLLBACK_UNCONFIRMED`, the amount is in `RECHARGE_SUSPENSE` | The saga asks the bank again from a deadline | `RechargeRollbackUnconfirmed`, and `RechargeHeldInSuspense` after an hour | Nothing yet, the saga still asks | None |
| Needs review | The same row with `review_needed_at` set | Nothing | `RechargeNeedsReview`. Listed on the Reviews page | Ask the bank again, resolve as refunded or as charged. Each writes a row of `review_action` with the reason code, the reason, the reference and the staff member | One person acts alone until [#34](https://github.com/chrysaor/jaypay-rs/issues/34) |
| Running since the Java version | `wallet_change.status = 0` with no row in `durably_saga` | Nothing. This version does not read the events of Axon Server | Nothing | Nothing | No alert and no list. Gap 2 |

## Direct change of a wallet

money-service, `POST /money/increase`, `/money/decrease` and `/money/refund`. Each is one transaction that writes the wallet change, the balance and the ledger entry, so there is no state between. A caller that gets no answer repeats the call with the same request id, which is applied once. The caller holds the state, see the flows below.

## Remittance

remittance-service. The truth is the `remittance` row and the ledger of money-service.

| State | Row | What moves it on | When recovery gives up | What a person can do | Missing |
| --- | --- | --- | --- | --- | --- |
| `REQUESTED`, `DEBITED`, `TRANSFERRING`, `REFUNDING` | `remittance.remittance_status`, with `sweep_attempts` | A repeat of the request, and the sweep, 60 seconds after the request and up to five times | `RemittanceSweepGaveUp`. Listed on the Reviews page | Try again, or refund the sender, which is refused while the debit is not confirmed. Each writes a row of `review_action` | One person acts alone until #34. A refund moves a `DEBITED` or `TRANSFERRING` remittance to `REFUNDING` without asking whether the credit or the bank transfer landed, so a refund of one that landed pays twice. Gap 3 |
| `REFUNDING` and money-service refuses the refund with `NOT_REFUNDABLE` | The same | The sweep, which gets the same refusal | The same alert and list | Try again, which gets the same refusal | The remittance cannot leave the list. Gap 4 |

## Payment

payment-service. The truth is the `payment` row and the ledger.

| State | Row | What moves it on | When recovery gives up | What a person can do | Missing |
| --- | --- | --- | --- | --- | --- |
| `REQUESTED` | `payment.payment_status`, with `sweep_attempts` | A repeat of the request, and the sweep, up to five times | `PaymentSweepGaveUp`. Listed on the Reviews page | Try again. The row of `review_action` is written before the debit is sent | While money-service stays down the payment cannot leave the list. Nothing asks money-service whether the debit happened without sending it. Gap 5 |
| A checkout session whose payment is `REQUESTED` | No row of its own: the session reads `OPEN` from the payment | The payment | As the payment | As the payment | None |

## Settlement and payout

payment-service settles `PAID` payments every 30 seconds. The truth is `payment`, `payout`, `payout_payment`, `payout_stop` and the ledger.

| State | Row | What moves it on | When recovery gives up | What a person can do | Missing |
| --- | --- | --- | --- | --- | --- |
| `PAID`, the merchant has no registered bank account or its lookup answers an error | `payment.payment_status = PAID` with `settlement_hold = NO_BANK_ACCOUNT` and `settlement_held_at`, no row of `payout` | The next run, every run. The hold is cleared once the ledger records the payout | Never gives up. `PaidPaymentNotPaidOut` with `reason="NO_BANK_ACCOUNT"` after an hour, and the Payouts page lists it | Read it on the Payouts page and have the merchant register an account | Nothing |
| `PAID`, the merchant is switched off | `payment` and `merchant.merchant_status` | Switching the merchant on, in the admin console | `PaidPaymentNotPaidOut` with `reason="MERCHANT_SWITCHED_OFF"` after an hour, and the Payouts page lists it | Switch the merchant on | The alert fires for as long as a merchant with paid payments stays off, see [0058](decisions/0058-a-paid-payment-that-is-not-paid-out-is-listed-with-its-reason-and-a-payout-is-only-asked-again.md) |
| `PAID`, no run has tried it | `payment`, no hold and no row of `payout` | The next run | `PaidPaymentNotPaidOut` with `reason="NOT_TRIED"` after an hour, which is the case while the payouts are stopped, the reconciliation cannot be read or banking-service does not answer | Lift the stop when that is the cause | Nothing |
| Payout sent, the bank has not answered | `payout.payout_status = UNCONFIRMED`, the amount is in the bank transfer clearing | The next run sends the same request id | `BankTransferNotConfirmed` and `PaidPaymentNotPaidOut` with `reason="PAYOUT_UNCONFIRMED"` after an hour. The Payouts page lists the payment and the payout | An operator asks the bank again with the same request id, with a reason code, a reason and a reference. `review_action` keeps the row, written before the bank is asked | While the payouts are stopped or the merchant is switched off neither a run nor a person asks, because the same request would pay when the bank never got it. Nothing asks the bank without sending. [0058](decisions/0058-a-paid-payment-that-is-not-paid-out-is-listed-with-its-reason-and-a-payout-is-only-asked-again.md) |
| Payout refused by the bank | `payout.payout_status = REFUSED`, the payment stays `PAID` | A new attempt, only once the merchant registered another account | `BankTransferNotConfirmed` and `PaidPaymentNotPaidOut` with `reason="PAYOUT_REFUSED"` after an hour. The Payouts page lists the payment and the payout | Read it on the Payouts page and have the merchant register another account | A refusal for a reason that passes is never sent again to the same account: a new request id to the same account is not built, see [0058](decisions/0058-a-paid-payment-that-is-not-paid-out-is-listed-with-its-reason-and-a-payout-is-only-asked-again.md) |
| Payout paid by the bank, the ledger has not confirmed it or the payment is not stored as settled | `payout.payout_status = PAID`, `payment.payment_status = PAID` | The next run, which the bank answers as a repeat | `PaidPaymentNotPaidOut` with `reason="PAYOUT_NOT_SETTLED"` after an hour | Nothing but waiting for money-service | Nothing |
| The ledger does not hold the debit of the payment as the payout asks: no debit of a payment under its request id, a debit to another merchant, of another payout or of another fee | `payment` stays `PAID` with `settlement_hold` `PAYMENT_DEBIT_NOT_IN_LEDGER`, `PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT`, `PAYMENT_DEBIT_OF_ANOTHER_AMOUNT` or `PAYMENT_DEBIT_OF_ANOTHER_FEE`, the `error` that money-service answered, and no row of `payout`. The ledger writes nothing | The next run asks the ledger again, and the hold is cleared when it records the payout | An error is logged each run. `PaymentDebitDoesNotMatchTheLedger` with the reason at once, `PaidPaymentNotPaidOut` with it after an hour, and the Payouts page lists it | Nothing in the console. Nothing is sent to the bank | No action corrects the ledger or the payment, and a payment taken before the ledger started in the Java version waits here for good, see [0063](decisions/0063-a-payout-whose-payment-debit-the-ledger-does-not-hold-is-refused.md) |
| The ledger refuses to record the payout for another reason, with 400 or 409 such as `PAYOUT_RECORDED_OTHERWISE` | `payment` stays `PAID` with `settlement_hold = LEDGER_REFUSED` | The next run asks the ledger again, and the hold is cleared when it records the payout | An error is logged each run. `PaidPaymentNotPaidOut` with `reason="LEDGER_REFUSED"` after an hour, and the Payouts page lists it | Nothing in the console | No action takes such a payment out of the list, see [0058](decisions/0058-a-paid-payment-that-is-not-paid-out-is-listed-with-its-reason-and-a-payout-is-only-asked-again.md) |
| `PAID`, the payments of the merchant do not reconcile with the ledger and the payouts | `payment` stays `PAID`. A row of `merchant_reconciliation_mismatch` without `resolved_at`, seen by two reconciliations | The next reconciliation that no longer sees the mismatch, every 5 minutes and in every settlement run, which fills `resolved_at` and pays out in the same run | An error is logged each reconciliation. `MerchantPaymentsDoNotReconcile` at once, `MerchantMismatchUnresolved` after an hour, `PaidPaymentNotPaidOut` with `reason="MERCHANT_NOT_RECONCILED"` after an hour, and the Payouts page lists the payment | Reconcile the merchant again with a reason, which writes a row of `review_action` and changes no money | A route without a screen, [#288](https://github.com/chrysaor/jaypay-rs/issues/288). Nothing compares the payouts with what banking-service sent, [#279](https://github.com/chrysaor/jaypay-rs/issues/279). The ledger is corrected only by a new entry, see [0068](decisions/0068-the-payments-of-each-merchant-are-reconciled-against-the-ledger-and-the-payouts.md) |
| The fee revenue of the ledger does not reconcile with the fees of the payments | A row of `merchant_reconciliation_mismatch` with `merchant_id` null and `equation = FEES` | The next reconciliation that no longer sees it | `MerchantMismatchUnresolved` after an hour | Reconcile again with a reason | It holds no payout, because it names no merchant |
| `PAID`, a refund after a payout of the same merchant waits for the ledger or for a wallet | `payment` stays `PAID` with no `payout_owed`. A row of `refund` with `after_payout` and `refund_status` `REQUESTED`, `AWAITING_APPROVAL` or `NO_WALLET_TO_RECEIVE` | The refund ending, then the next run | `PaidPaymentNotPaidOut` with `reason="REFUND_IN_PROGRESS"` after an hour, and the alerts of the refund. The Payouts page lists the payment | What the refund allows, see Refund below | Every unstarted payout of the merchant waits, not only the payout of that payment, see [0072](decisions/0072-a-refund-after-the-payout-is-owed-by-the-merchant-and-kept-back-from-its-next-payouts.md) |
| `PAID`, the merchant owes more for refunds after its payouts than its unstarted payouts are worth | `payment` stays `PAID` with no `payout_owed`. `merchant.negative_balance_since` keeps when it began, and the ledger holds what it owes in `MERCHANT_RECEIVABLES:<merchantId>` | New sales of the merchant that cover what it owes, at the next run, which keeps it back from the payouts and clears `negative_balance_since` | `MerchantBalanceNegativeTooLong` once it lasts longer than `PAYMENT_NEGATIVE_BALANCE_OVERDUE_AFTER_SECONDS`, 7 days, with an error logged each run. `PaidPaymentNotPaidOut` with `reason="MERCHANT_BALANCE_NEGATIVE"` after an hour. `GET /settlement/negative-balances` lists the merchant with what it owes and is owed, and the Payouts page lists the payment | Nothing in the console | Gap 12 |
| A payout started, then a refund came, while the transfer waits for the bank | `payment.payout_owed` and `payout_offset` fixed when the payout started, `payout.payout_status = UNCONFIRMED`, and the refund with `after_payout` | The rows of the payout above. The refund moves on its own and its share becomes what the merchant owes | The alerts of the payout and of the refund | The same as for the payout and the refund | Nothing. The amount sent does not change, so a repeat sends the same request |
| Payouts stopped | A row of `payout_stop` without `lifted_at` | An admin lifts it | `SettlementPayoutsStopped` | Lift with a reason. The row keeps who lifted it, why and when, and no row is deleted | The lift is a route without a screen. Gap 8 |

## Refund

payment-service. The truth is the `refund` row, the running totals `refunded_amount`, `refunded_fee` and `refund_count` of its payment, and the entry `refund:<paymentId>:<refundId>` of the ledger. A refund the request refuses is stored as `REFUSED` with its reason, so no state is unknown. A refund of a payment whose payout started is stored with `after_payout`, and its share is owed by the merchant in `MERCHANT_RECEIVABLES:<merchantId>` until later payouts keep it back. See [0070](decisions/0070-a-paid-payment-is-refunded-in-full-or-in-part-until-its-payout-starts.md) and [0072](decisions/0072-a-refund-after-the-payout-is-owed-by-the-merchant-and-kept-back-from-its-next-payouts.md).

| State | Row | What moves it on | When recovery gives up | What a person can do | Missing |
| --- | --- | --- | --- | --- | --- |
| `REQUESTED` | `refund.refund_status`, committed with the totals of the payment before the ledger is asked, with `sweep_attempts` and `last_tried_at`. The payment is not paid out while it stays | A repeat of the request with the same `Idempotency-Key`, and the sweep every 30 seconds, which asks the ledger again with the same entry key | Never gives up. `RefundNotRecorded` after 15 minutes | Ask again from `GET /settlement/refunds?status=REQUESTED`, with a reason that `review_action` keeps | No screen yet |
| `NO_WALLET_TO_RECEIVE` | `refund.refund_status`, the ledger did not move. The payment is not paid out while it stays | An operator | `RefundHasNoWalletToReceiveIt` at once | Ask again once the payer has a wallet, or close it with a reason and a reference to the evidence, which both require. Closing makes it `REFUSED` with `CLOSED_BY_STAFF` and gives the amount back to what is refundable. `review_action` keeps the row with `refund_id` | No screen yet |
| `AWAITING_APPROVAL` | `refund.refund_status` with `approval_reason`, committed with the totals of the payment, the ledger not asked. The payment and every payout of the merchant after its payout wait while it stays | An operator who did not ask for it, see [0073](decisions/0073-refunds-are-controlled-for-each-merchant-and-over-the-limit-of-a-day-wait-for-another-operator.md) | Never gives up. `RefundAwaitingApprovalTooLong` after an hour, and `GET /settlement/refunds?status=AWAITING_APPROVAL` lists it | Approve, which makes it `REQUESTED` and asks the ledger, or refuse, which makes it `REFUSED` with `REFUSED_BY_APPROVER` and gives the amount back. Each writes a row of `refund_approval` with the requester, the approver, the amount, the reason code, the reason and the reference in the transaction of the change. A ledger that does not answer after the approval leaves it `REQUESTED`, which the sweep and `RefundNotRecorded` take over | No screen yet. One operator approves whatever the amount until [#34](https://github.com/chrysaor/jaypay-rs/issues/34) |
| `SUCCEEDED` after the payout, the merchant still owes its share | `refund.after_payout`, and the receivable of the merchant in the ledger less the `payout_offset` of its later payouts | The next payouts of the merchant, which keep it back | `MerchantBalanceNegativeTooLong` while it owes more than it is owed for too long, and `GET /settlement/negative-balances` | Nothing in the console | Gap 12 |
| `SUCCEEDED`, `REFUSED` | Final, with `ledger_entry_key` or `refusal_reason` and `concluded_at` | Nothing | | | |

## Webhook to a merchant

payment-service. The truth is `durably_outbox` until the dispatcher takes an event, then `webhook_event` and a row of `webhook_delivery` for each endpoint. The money has moved already: a webhook only tells the merchant, so a lost one costs the merchant its knowledge of a refund, not money. See [0074](decisions/0074-a-merchant-is-told-about-its-refunds-by-a-signed-webhook-sent-at-least-once-from-the-outbox.md).

| State | Row | What moves it on | When recovery gives up | What a person can do | Missing |
| --- | --- | --- | --- | --- | --- |
| The event waits in the outbox | `durably_outbox`, committed with the change of the refund | The dispatcher of every instance, every second, which writes `webhook_event` and the deliveries once | Never gives up. `OutboxMessageWaits` after 5 minutes | Nothing | No page lists the messages that wait. Gap 1 |
| `PENDING`, not yet tried or waiting for a retry | `webhook_delivery.delivery_status` with `attempts`, `last_status_code`, `last_error`, `last_tried_at` and `next_attempt_at` | The senders of every instance, every second, at most one delivery of each endpoint at a time, after 30 seconds doubling up to an hour | After the twelfth failed attempt it becomes `FAILED` | Read it from `GET /settlement/webhook-deliveries?status=PENDING` or `GET /merchants/{merchantId}/webhook-deliveries?status=PENDING`. Disabling the endpoint makes it `FAILED`, recorded in `webhook_endpoint_change` | No screen yet. No alert on the age of a pending delivery: `jaypay_webhook_deliveries_pending_oldest_age_seconds` is served, and none reads it |
| `PENDING`, held by a sender | The same row with `lease_token` and `lease_until`, 60 seconds | The answer, recorded only under the same lease. A sender that died leaves the lease, and another sender takes the delivery again once it runs out, with the same event id | As above | As above | The merchant may receive the event twice, and tells the copies apart by `JayPay-Event-Id` |
| `FAILED` | `webhook_delivery.delivery_status` with `failed_at` and the last error | A resend | `WebhookDeliveriesFailed` while one failed in the last 24 hours, and `GET /settlement/webhook-deliveries` lists it | The merchant or staff resend it with a reason, which `webhook_delivery_action` keeps with the status and the attempts before, and it becomes `PENDING` with a fresh count | No screen yet. An endpoint that keeps failing stays `ENABLED` |
| `SUCCEEDED` | Final, with `delivered_at` and the status the endpoint answered | Nothing | | | |

## Bank transfer

banking-service. The truth is `bank_transfer`.

| State | Row | What moves it on | When recovery gives up | What a person can do | Missing |
| --- | --- | --- | --- | --- | --- |
| `PENDING` | `bank_transfer.status`, committed before the bank is asked. `asks` counts how often the bank was asked and `asked_at` holds the last time: `asks = 0` means the bank was never asked, more means it may have been and the answer is not known. `sending_until` says that a request holds the transfer now | The same request sent again, once the lease of 30 seconds of a request that stopped ran out. banking-service retries nothing itself: the saga, the sweep of a remittance and the settlement run are what send it again | The alert and list of the flow that sent it | Through the flow that sent it | banking-service has no list of its own of transfers that stay `PENDING`. A row written by the Java version keeps `asks = 0` whatever happened |

## Messages

| State | Row | What moves it on | When recovery gives up | What a person can do | Missing |
| --- | --- | --- | --- | --- | --- |
| A message waits in the outbox | `durably_outbox` | The relay and the dispatchers, without an end | `OutboxMessageWaits` after 5 minutes | Nothing | No page lists the messages that wait. Gap 1 |
| A deadline is overdue or failed | `durably_deadline` | Any instance, until its attempts are used | `DeadlineOverdue`, `DeadlineFailed` | Nothing | A failed deadline is not listed and cannot be run again. Gap 1 |
| A record of `jaypay.wallet.recharged` or `jaypay.flow.events` that a reader cannot read, or that PostgreSQL refuses | Nothing. The reader logs it and counts it as handled | Nothing | Nothing | Nothing | No row, no alert, no list. Gap 9 |
| A flow step that Kafka did not take | Nothing. The step is dropped and counted in `flow_steps_dropped_total` | Nothing | `FlowStepsDropped` | Nothing | By design, see [message-guarantees.md](message-guarantees.md): the step only shows what happened, and the tables of the service hold it. [#38](https://github.com/chrysaor/jaypay-rs/issues/38) decides whether to keep it |

## Ledger

| State | Row | What moves it on | When recovery gives up | What a person can do | Missing |
| --- | --- | --- | --- | --- | --- |
| The ledger does not reconcile | The reconciliation of money-service, read each minute | Nothing | `LedgerDoesNotReconcile`, `LedgerEntryUnbalanced`, `LedgerNotReconciled`. The settlement stops the payouts | Nothing corrects the ledger | [#34](https://github.com/chrysaor/jaypay-rs/issues/34): an adjustment entry that a second person approves |
| An item stays in the direct top-up clearing | `ledger_line` of that account | Nothing closes it | Nothing, its age only grows | Nothing | [#33](https://github.com/chrysaor/jaypay-rs/issues/33): the reconciliation against the statement of the bank |

## Gaps

| Gap | What is missing | Where it goes |
| --- | --- | --- |
| 1 | A failed deadline and a message that waits in the outbox have an alert and no list, and a failed deadline cannot be run again. A top-up whose deadline failed stays running | No issue yet |
| 2 | A top-up the Java version left running has no alert and no list | No issue yet. A line in [limitations.md](limitations.md) instead, if the owner accepts it |
| 3 | A refund by hand does not check whether the credit or the bank transfer landed | #34, with the second person |
| 4 | A refund that money-service refuses with `NOT_REFUNDABLE` cannot leave the review list | No issue yet |
| 5 | A payment stuck while money-service is down cannot be closed, and nothing asks whether a debit happened | No issue yet, see decision [0051](decisions/0051-a-payment-the-sweep-gave-up-on-is-only-tried-again-by-hand.md) |
| 6 | A paid payment that waits for a bank account or for a merchant that is switched off was in no alert and no list | Closed by [#266](https://github.com/chrysaor/jaypay-rs/issues/266): `PaidPaymentNotPaidOut` and the Payouts page name every paid payment that is not paid out, with its reason |
| 7 | A payout that is unconfirmed, refused or recorded otherwise had at most an alert on the clearing account and no list or action | [#266](https://github.com/chrysaor/jaypay-rs/issues/266) lists them and lets an operator ask the bank again about an unconfirmed payout. Paying again under a new request id and closing a payout by hand are not built, see [0058](decisions/0058-a-paid-payment-that-is-not-paid-out-is-listed-with-its-reason-and-a-payout-is-only-asked-again.md) |
| 8 | The payout stop is lifted through a route without a screen | No issue yet |
| 9 | A record a Kafka reader cannot process leaves a log line only | [#221](https://github.com/chrysaor/jaypay-rs/issues/221) |
| 10 | banking-service asked the bank inside the transaction that inserted the `PENDING` row, so a request that stopped after the bank was asked kept no row | Closed by [#244](https://github.com/chrysaor/jaypay-rs/issues/244): the row is committed first |
| 11 | The payments of a merchant could part from the ledger and the payouts unseen, and its payouts went on | Closed by [#283](https://github.com/chrysaor/jaypay-rs/issues/283): the reconciliation of each merchant stores the mismatch, raises an alert and holds the payouts of that merchant. The mismatches have no screen yet, [#288](https://github.com/chrysaor/jaypay-rs/issues/288), and the payouts are not compared with banking-service, [#279](https://github.com/chrysaor/jaypay-rs/issues/279) |
| 12 | A merchant that owes more for refunds after its payouts than it is owed has an alert and a list, but no action to collect what it owes or to write it off, so it waits for new sales | No issue yet |

## A stop between two writes

Can a process stop between two writes so that money moved and no row says so? Read in the source, not tested here; [#209](https://github.com/chrysaor/jaypay-rs/issues/209) tests it.

- A remittance and a payment store their row and commit it before any call to money-service, and every call carries a request id made from that row. A stop after a call leaves the row in the state before the call, and the repeat of the call is applied once.
- A payout stores its attempt as `UNCONFIRMED` before the transfer is sent.
- A bank transfer commits its row as `PENDING` before the bank is asked, takes a lease on it, and commits the answer after. A stop after the bank was asked leaves the row with `asks` above 0, and the repeat asks the bank again under the same request id once the lease ran out. That the money moves once then still rests on the bank remembering the request id. The Toxiproxy tests of #209 found that the row was missing before [#244](https://github.com/chrysaor/jaypay-rs/issues/244).
- The saga writes the wallet change, the saga and the first call in one transaction, and each answer moves the saga in the transaction that writes the next call.
- A wallet change of money-service writes the balance and the ledger entry in one transaction.
