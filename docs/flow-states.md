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
| Running | `wallet_change.status = 0`, a row of `durably_saga`, a row of `durably_outbox` for the call that waits | The answer of membership-service or banking-service. A call without an answer is sent again without an end. A deadline of 60 seconds in `durably_deadline` ends the top-up as failed. A deadline that fails is run again up to 10 times, at most 30 seconds apart | A call does not give up: `OutboxMessageWaits` 5 minutes after it was written. `DeadlineOverdue` 5 minutes after the deadline was first due, whether no worker ran it or it is retried. Both are listed on the Reviews page after a minute, with the top-up, the attempts and the last error. After 10 attempts the deadline fails, see the next row | Cancel a call that can never be sent, `POST /money/late-work/messages/{messageId}/cancel`: the later calls of the top-up go on and the deadline ends the top-up, with the rollback at the bank when the charge was asked for. It writes a row of `review_action` with the reason code, the reason, the reference, the staff member and, in `subject`, the message and its kind. A message that a sender holds, and a top-up without a deadline, are refused | None. See decision [0061](decisions/0061-a-deadline-of-a-top-up-fails-after-ten-attempts-and-a-person-acts-on-late-work.md) |
| Deadline failed | A row of `durably_deadline` with `failed_at` set, for a top-up that is running, rolling back or asked about its rollback. `wallet_change.status` stays what it was | Nothing | `DeadlineFailed`. Listed on the Reviews page twice: the top-up under the reviews with the state `DEADLINE_FAILED`, and the deadline under the late deadlines as stopped, both with the attempts and the last error | Run the deadline again, `POST /money/late-work/deadlines/{deadlineId}/run-again`, once the cause in the last error is gone: it is due at once with 10 attempts. It writes a row of `review_action` like the cancellation, with the deadline in `subject` | No action ends the top-up without its deadline, so a deadline whose cause stays fails again. One person acts alone until [#34](https://github.com/chrysaor/jaypay-rs/issues/34) |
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
| `PAID`, the merchant has no registered bank account or its lookup fails | `payment.payment_status = PAID`, no row of `payout` | The next run, every run | Never gives up. An error is logged each run | Nothing in the console | No alert and no list says that a payment waits for an account. Gap 6 |
| `PAID`, the merchant is switched off | `payment` and `merchant.merchant_status` | Switching the merchant on, in the admin console | Nothing | Switch the merchant on | The Settlement page does not say which payments wait for this. Gap 6 |
| Payout sent, the bank has not answered | `payout.payout_status = UNCONFIRMED`, the amount is in the bank transfer clearing | The next run sends the same request id | `BankTransferNotConfirmed` after an hour | Nothing | No page lists the payouts that wait. Gap 7 |
| Payout refused by the bank | `payout.payout_status = REFUSED`, the payment stays `PAID` | A new attempt, only once the merchant registered another account | `BankTransferNotConfirmed` after an hour, because the item stays in the clearing. An error is logged | Nothing | A refusal for a reason that passes is never sent again to the same account, and no page lists it. Gap 7 |
| The ledger answers `PAYOUT_RECORDED_OTHERWISE` | `payment` stays `PAID` | Nothing | An error is logged | Nothing | No alert and no list. Gap 7 |
| Payouts stopped | A row of `payout_stop` without `lifted_at` | An admin lifts it | `SettlementPayoutsStopped` | Lift with a reason. The row keeps who lifted it, why and when, and no row is deleted | The lift is a route without a screen. Gap 8 |

## Bank transfer

banking-service. The truth is `bank_transfer`.

| State | Row | What moves it on | When recovery gives up | What a person can do | Missing |
| --- | --- | --- | --- | --- | --- |
| `PENDING` | `bank_transfer.status`, committed before the bank is asked. `asks` counts how often the bank was asked and `asked_at` holds the last time: `asks = 0` means the bank was never asked, more means it may have been and the answer is not known. `sending_until` says that a request holds the transfer now | The same request sent again, once the lease of 30 seconds of a request that stopped ran out. banking-service retries nothing itself: the saga, the sweep of a remittance and the settlement run are what send it again | The alert and list of the flow that sent it | Through the flow that sent it | banking-service has no list of its own of transfers that stay `PENDING`. A row written by the Java version keeps `asks = 0` whatever happened |

## Messages

| State | Row | What moves it on | When recovery gives up | What a person can do | Missing |
| --- | --- | --- | --- | --- | --- |
| A message waits in the outbox | `durably_outbox`, with `attempts`, `last_error` and `published_at` | The relay and the dispatchers, without an end | `OutboxMessageWaits` after 5 minutes. Listed on the Reviews page after a minute, from `GET /money/late-work` | Cancel it when it is a call of a top-up, see Running above. Nothing for `wallet-recharged`, a credited top-up on its way to Kafka | A `wallet-recharged` message that Kafka never takes is not cancelled, because nothing else would tell the other services, and it holds back the later ones of its member. No issue yet |
| A deadline is late | `durably_deadline`, with `attempts`, `last_error` and `first_due_at` | Any instance, again after each failure, 10 times | `DeadlineOverdue` 5 minutes after it was first due. A retry does not reset that time. Listed on the Reviews page after a minute. After the tenth failure `failed_at` is set, `DeadlineFailed` fires and the list shows it as stopped whatever its age | Run a failed deadline again, see Deadline failed above. Nothing while it is still tried | None |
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
| 1 | A failed deadline and a message that waits in the outbox had an alert and no list, and a deadline that kept failing had no alert, because each retry reset the time `DeadlineOverdue` measures | Closed by [#262](https://github.com/chrysaor/jaypay-rs/issues/262) and [#272](https://github.com/chrysaor/jaypay-rs/issues/272): a deadline of a top-up fails after 10 attempts and its top-up is listed for review as `DEADLINE_FAILED`, the alert counts from the time it was first due, the Reviews page lists the late deadlines and the waiting messages, and a person runs a failed deadline again or cancels a call, each with a recorded reason. What stays: no action ends a top-up whose deadline cannot succeed, and a `wallet-recharged` message that can never be sent is not cancelled |
| 2 | A top-up the Java version left running has no alert and no list | No issue yet. A line in [limitations.md](limitations.md) instead, if the owner accepts it |
| 3 | A refund by hand does not check whether the credit or the bank transfer landed | #34, with the second person |
| 4 | A refund that money-service refuses with `NOT_REFUNDABLE` cannot leave the review list | No issue yet |
| 5 | A payment stuck while money-service is down cannot be closed, and nothing asks whether a debit happened | No issue yet, see decision [0051](decisions/0051-a-payment-the-sweep-gave-up-on-is-only-tried-again-by-hand.md) |
| 6 | A paid payment that waits for a bank account or for a merchant that is switched off is in no alert and no list | No issue yet, one with gap 7 |
| 7 | A payout that is unconfirmed, refused or recorded otherwise has at most an alert on the clearing account and no list or action | No issue yet, one with gap 6 |
| 8 | The payout stop is lifted through a route without a screen | No issue yet |
| 9 | A record a Kafka reader cannot process leaves a log line only | [#221](https://github.com/chrysaor/jaypay-rs/issues/221) |
| 10 | banking-service asked the bank inside the transaction that inserted the `PENDING` row, so a request that stopped after the bank was asked kept no row | Closed by [#244](https://github.com/chrysaor/jaypay-rs/issues/244): the row is committed first |

## A stop between two writes

Can a process stop between two writes so that money moved and no row says so? Read in the source, not tested here; [#209](https://github.com/chrysaor/jaypay-rs/issues/209) tests it.

- A remittance and a payment store their row and commit it before any call to money-service, and every call carries a request id made from that row. A stop after a call leaves the row in the state before the call, and the repeat of the call is applied once.
- A payout stores its attempt as `UNCONFIRMED` before the transfer is sent.
- A bank transfer commits its row as `PENDING` before the bank is asked, takes a lease on it, and commits the answer after. A stop after the bank was asked leaves the row with `asks` above 0, and the repeat asks the bank again under the same request id once the lease ran out. That the money moves once then still rests on the bank remembering the request id. The Toxiproxy tests of #209 found that the row was missing before [#244](https://github.com/chrysaor/jaypay-rs/issues/244).
- The saga writes the wallet change, the saga and the first call in one transaction, and each answer moves the saga in the transaction that writes the next call. Before that transaction `POST /money/increase-eda` asks banking-service for the registered account, which only reads: a stop there leaves no row and moved no money, and the same request sent again starts from the beginning.
- A wallet change of money-service writes the balance and the ledger entry in one transaction.
