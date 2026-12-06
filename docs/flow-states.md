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

money-service, `POST /money/increase`, `/money/decrease` and `/money/refund`. Each is one transaction that writes the wallet change, the balance and the ledger entry, so there is no state between. A caller that gets no answer repeats the call with the same request id, which is applied once. The caller holds the state, see the flows below. `POST /money/increase/void` stores a `wallet_change` row with the status `VOIDED` under a request id that no increase took yet. The row is final: an increase that arrives under the id is answered with the status `4` and moves no money, and the row has no ledger entry.

## Remittance

remittance-service. The truth is the `remittance` row and the ledger of money-service. Since [#280](https://github.com/chrysaor/jaypay-rs/issues/280) a transfer to a bank account is asked about before it is sent again, decision [0065](decisions/0065-a-remittance-asks-the-bank-about-its-transfer-before-it-sends-or-refunds.md), and the row keeps the last answer of the bank: `bank_answer`, `bank_answered_at`, `bank_processing_since`, `bank_refusal_code`, `bank_refusal_message` and `bank_answer_mismatch`, and since [#298](https://github.com/chrysaor/jaypay-rs/issues/298) `bank_unreached_since`. No state of a remittance only says that the answer of the bank is not known: each answer has a name, and each name a next step. A transfer the bank does not settle is closed by a person with evidence, decision [0071](decisions/0071-a-person-closes-a-remittance-the-bank-does-not-settle-with-evidence.md).

| State | Row | What moves it on | When recovery gives up | What a person can do | Missing |
| --- | --- | --- | --- | --- | --- |
| `REQUESTED`, `DEBITED`, `REFUNDING` | `remittance.remittance_status`, with `sweep_attempts` | A repeat of the request, and the sweep, 60 seconds after the request and up to five times | `RemittanceSweepGaveUp`. Listed on the Reviews page with the reason `SWEEP_GAVE_UP` | Try again, or refund the sender. A refund first voids the request id of the credit at money-service and refunds only when the id is void. It is refused while the debit is not confirmed, when the credit was applied, which completes the remittance instead, and when the void gets no answer. Each action, a refused refund too, writes rows of `review_action` with its outcome and the request id it voided, and `lastError` of the list says why the last refund was refused | One person acts alone until #34 |
| `TRANSFERRING`, asked and not settled | The same, `bank_answer` empty, `BANK_DID_NOT_ANSWER`, `BANKING_DID_NOT_ANSWER` or `BEING_SENT`, `bank_answered_at`, and for the last three `bank_unreached_since`, the first time the inquiry did not reach the bank | A repeat of the request and the sweep ask the bank through `POST /banking/firmbanking/inquire` before they send anything. `APPLIED` completes the remittance once the ledger confirmed the transfer. `REFUSED` and `NEVER_RECEIVED` refund the sender and keep the code and the words of a refusal. `REFUSED_BUT_MOVED` completes it as a mismatch, see below. `STILL_PROCESSING` waits, see below. `BEING_SENT`, `BANK_DID_NOT_ANSWER` and no answer of banking-service change nothing but the answer and its time, and every sweep asks again, without the limit of five. `NO_TRANSFER` sends the transfer under the same request id | With no answer stored, `RemittanceSweepGaveUp` after five sweeps and the reason `SWEEP_GAVE_UP`. Once the inquiry has not reached the bank for longer than `REMITTANCE_BANK_PROCESSING_REVIEW_SECONDS`, `RemittanceBankNotReached` and the reason `BANK_NOT_REACHED`, with the last answer of the bank | Close it as paid or as not paid with the reference of the evidence from the bank, `POST /remittance/reviews/{remittanceId}/close-as-paid` or `/close-as-not-paid`, once it is listed as `BANK_NOT_REACHED`. Both ask the bank once more, and a settled answer decides instead of the person. Closing as paid confirms the transfer in the ledger and completes the remittance, and is refused with `TRANSFER_NEVER_SENT` when banking-service has no transfer. Closing as not paid voids the transfer at banking-service and refunds the sender only when the transfer is void, and is refused with `BANK_CANNOT_VOID` when banking-service sent it to the bank. Try again, which asks the bank first. Refund the sender, which asks the bank first: it refunds after `REFUSED`, `NEVER_RECEIVED` or no transfer, through the void of banking-service, completes the remittance after `APPLIED` or `REFUSED_BUT_MOVED` and is refused with `BANK_ANSWER_UNKNOWN` only while the bank is processing it, it is being sent or the bank cannot be reached. The outcome of `review_action` names which: `BANK_STILL_PROCESSING`, `TRANSFER_BEING_SENT` or `BANK_NOT_REACHED` | One person acts alone until #34 |
| `TRANSFERRING`, the bank still processes it | `bank_answer = 'STILL_PROCESSING'` and `bank_processing_since`, the first time the bank said so | The sweep asks again each time it runs, without the limit of five, until the bank settles it | `RemittanceBankStillProcessing` once the bank said so for longer than `REMITTANCE_BANK_PROCESSING_REVIEW_SECONDS`, 3600 by default. Listed with the reason `BANK_STILL_PROCESSING` | Close it as paid or as not paid with the reference of the evidence from the bank, as above. Try again, which asks the bank. A refund is refused with the outcome `BANK_STILL_PROCESSING` while the bank says so | Closing as not paid is refused with `BANK_CANNOT_VOID` for a transfer banking-service sent to the bank, so only closing as paid or the bank ends such a one. One person acts alone until #34 |
| `COMPLETED`, the bank refused although the money moved | `bank_answer = 'REFUSED_BUT_MOVED'`, `bank_answer_mismatch = true`, `bank_refusal_code`, `bank_refusal_message` | Final: the money landed, so the sender is not refunded. The answer of the transfer route with `bankDecision` `REFUSED` and `moneyMoved` `true` ends a remittance the same way | `RemittanceBankAnswerMismatch` while one is not confirmed. Listed with the reason `BANK_ANSWER_MISMATCH` | Confirm the mismatch with a reason and the reference of the evidence from the bank, `POST /remittance/reviews/{remittanceId}/confirm-bank-mismatch`. It writes a row of `review_action` with the action `CONFIRM_BANK_MISMATCH`, and the remittance leaves the list. Try again and refund are refused with `ACTION_DOES_NOT_FIT` | One person acts alone until #34 |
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

banking-service. The truth is `bank_transfer`. Every state is listed here, the final ones too, because since [#278](https://github.com/chrysaor/jaypay-rs/issues/278) none of them only says that the answer is not known. The bank answers two things apart, decision [0062](decisions/0062-banking-service-asks-the-bank-about-a-transfer-without-sending-it.md): its decision, `bank_decision`, and whether the money moved, `money_moved`. A refusal carries `refusal_code` and `refusal_message`. `POST /banking/firmbanking/inquire` asks the bank without sending the transfer and stores the answer with `inquired_at` and `inquiry_answer`.

| State | Row | What moves it on | When recovery gives up | What a person can do | Missing |
| --- | --- | --- | --- | --- | --- |
| Stored, never sent | `status = 'PENDING'`, `asks = 0`, `sending_until` empty or past. The row is committed before the bank is asked | The request that stored it takes the lease at once. Otherwise the same request sent again, a void, or an inquiry, which the bank answers with never received | The alert and list of the flow that sent it | A refund by hand of a remittance voids it through `POST /banking/firmbanking/void`: it becomes `CANCELLED` and is never sent | banking-service has no list of its own of `PENDING` transfers. A row written by the Java version keeps `asks = 0` whatever happened, so a void takes it although the bank may have been asked |
| Being sent | `PENDING`, `sending_until` in the future, `asks` counted up by the send | The answer of the bank, which gets 30 seconds and is stored even when the caller left, decision [0060](decisions/0060-the-bank-gets-30-seconds-and-a-transfer-outlives-its-caller.md). A process that stopped leaves the lease, and the next request or inquiry takes the row once the 60 seconds ran out | The alert and list of the flow that sent it | Nothing while the lease holds: a void answers `BANK_ANSWER_UNKNOWN` and an inquiry `BEING_SENT` | None |
| Being asked about | `PENDING`, `sending_until` in the future, `asks` unchanged | The answer of the bank to the inquiry, within 30 seconds. A send waits up to 5 seconds and answers that the transfer is not confirmed. A process that stopped leaves the lease, and the next inquiry or request takes the row after 60 seconds | The alert and list of the flow that sent it | Send the inquiry again after the lease | None |
| Sent, answer lost | `PENDING`, `asks > 0`, no lease, `inquiry_answer` empty or `STILL_PROCESSING` from an earlier inquiry | An inquiry, which settles it by the answer of the bank without sending it. The same request sent again also moves it, and asks the bank under the same id | The alert and list of the flow that sent it: a remittance `TRANSFERRING` in the review list, a payout `UNCONFIRMED`, a top-up `ROLLBACK_UNCONFIRMED` | `POST /banking/firmbanking/inquire`. A void answers `BANK_ANSWER_UNKNOWN` and changes nothing | A remittance asks it since [#280](https://github.com/chrysaor/jaypay-rs/issues/280). A payout and a top-up do not yet, [#279](https://github.com/chrysaor/jaypay-rs/issues/279). No person can call it through the gateway or the admin console |
| Still processing at the bank | `PENDING`, `bank_decision = 'ACCEPTED'`, `money_moved = false`, `inquiry_answer = 'STILL_PROCESSING'`, `inquired_at` | The next inquiry. The same request sent again asks the bank under the same id | The alert and list of the flow that sent it | Send the inquiry again | The sweep of a remittance asks again on its own. Nothing asks for a payout or a top-up |
| Accepted and moved | `SUCCEEDED`, `bank_decision = 'ACCEPTED'`, `money_moved = true`. `inquiry_answer = 'LANDED'` when an inquiry settled it | Final | None | None needed | None |
| Refused, not moved | `FAILED`, `bank_decision = 'REFUSED'`, `money_moved = false`, `failure_reason = 'BANK_REFUSED'`, `refusal_code`, `refusal_message`. `inquiry_answer = 'REFUSED'` when an inquiry settled it | Final. Sending it again is safe for the money, and the same id answers the stored refusal | None | The flow that sent it refunds or fails, as for any refusal | A refusal that the send got is stored as not moved without asking, because only an inquiry says whether money moved |
| Refused, but moved | `REFUSED_BUT_MOVED`, `bank_decision = 'REFUSED'`, `money_moved = true`, `refusal_code`, `refusal_message`, `inquiry_answer = 'REFUSED_BUT_MOVED'` | Final, and never sent again. The same request answers `transferStatus` `SUCCEEDED` with `bankDecision` `REFUSED` and `moneyMoved` `true`, a void answers `APPLIED`, a charge `0` and a rollback treats the charge as landed | `BankTransferRefusedButMoved` while `jaypay_bank_transfers_refused_but_moved` is above 0 | For a remittance, confirm the mismatch on the Reviews page | No list and no action for a payout or a top-up. Gap 11 |
| Never received | `FAILED`, `money_moved = false`, `failure_reason = 'NEVER_RECEIVED'`, `inquiry_answer = 'NEVER_RECEIVED'` | Final. The `UPDATE` that stores the answer closes the request id, so the transfer can never be sent under it | None | The flow that sent it treats it as refused and moved nothing | A send that stalled past its lease can still reach the bank after the id was closed |
| Void | `CANCELLED` | Final. A request under the id answers `FAILED` without asking the bank | None | None needed | None |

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
| 3 | Closed. A refund by hand voids the credit or the bank transfer first, decision [0055](decisions/0055-a-refund-by-hand-voids-the-credit-or-the-transfer-first.md) | [#256](https://github.com/chrysaor/jaypay-rs/issues/256) |
| 4 | A refund that money-service refuses with `NOT_REFUNDABLE` cannot leave the review list | No issue yet |
| 5 | A payment stuck while money-service is down cannot be closed, and nothing asks whether a debit happened | No issue yet, see decision [0051](decisions/0051-a-payment-the-sweep-gave-up-on-is-only-tried-again-by-hand.md) |
| 6 | A paid payment that waits for a bank account or for a merchant that is switched off is in no alert and no list | No issue yet, one with gap 7 |
| 7 | A payout that is unconfirmed, refused or recorded otherwise has at most an alert on the clearing account and no list or action | No issue yet, one with gap 6 |
| 8 | The payout stop is lifted through a route without a screen | No issue yet |
| 9 | A record a Kafka reader cannot process leaves a log line only | [#221](https://github.com/chrysaor/jaypay-rs/issues/221) |
| 10 | banking-service asked the bank inside the transaction that inserted the `PENDING` row, so a request that stopped after the bank was asked kept no row | Closed by [#244](https://github.com/chrysaor/jaypay-rs/issues/244): the row is committed first |
| 11 | A bank transfer that the bank refused although its money moved, `REFUSED_BUT_MOVED`, has an alert and no list or action when a payout or a top-up sent it, and those flows do not ask the bank about a transfer yet. A remittance asks, lists the mismatch and lets a person confirm it since [#280](https://github.com/chrysaor/jaypay-rs/issues/280) | [#279](https://github.com/chrysaor/jaypay-rs/issues/279) for the payout and the top-up |

## A stop between two writes

Can a process stop between two writes so that money moved and no row says so? Read in the source, not tested here; [#209](https://github.com/chrysaor/jaypay-rs/issues/209) tests it.

- A remittance and a payment store their row and commit it before any call to money-service, and every call carries a request id made from that row. A stop after a call leaves the row in the state before the call, and the repeat of the call is applied once.
- A payout stores its attempt as `UNCONFIRMED` before the transfer is sent.
- A bank transfer commits its row as `PENDING` before the bank is asked, takes a lease on it, and commits the answer after. A stop after the bank was asked leaves the row with `asks` above 0, and the repeat asks the bank again under the same request id once the lease of 60 seconds ran out. A caller that leaves does not stop the request: it goes on to the answer of the bank and stores it. That the money moves once then still rests on the bank remembering the request id. An inquiry takes the same lease and stores the answer of the bank in one `UPDATE` that only changes the row while that lease is still its own. A stop between the answer and that `UPDATE` leaves the row `PENDING` with a lease that runs out, and the next inquiry or request decides. The Toxiproxy tests of #209 found that the row was missing before [#244](https://github.com/chrysaor/jaypay-rs/issues/244).
- The saga writes the wallet change, the saga and the first call in one transaction, and each answer moves the saga in the transaction that writes the next call.
- A wallet change of money-service writes the balance and the ledger entry in one transaction.
