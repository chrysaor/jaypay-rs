# 0323. The sender of one payout for each payment is deleted

## Release

0.23.0

## Status

accepted

## Context

0.23.0 pays a merchant once a banking day with one batch, decision [0291](0291-a-merchant-is-paid-once-a-banking-day-by-one-transfer-for-many-payments.md). Until now `main` held two senders side by side: the batches behind `PAYMENT_PREPARE_PAYOUTS`, and the run of 0.22.0 that sent one transfer for each payment every 30 seconds, with the actions of the staff on such a payout and the requests that moved an environment from one to the other, the closure, the preview, the forecast and the handover.

A database now starts on 0.23.0 only with every payout of the old sender ended, and keeps the ended ones in `old_payout`, decision [0322](0322-a-database-with-old-payouts-that-are-not-ended-does-not-start-and-the-ended-ones-are-kept-in-a-table-of-their-own.md). An environment on 0.23.0 does not go back to the old payouts, decision [0320](0320-an-environment-on-0-23-0-does-not-go-back-to-the-old-payouts.md). So the old sender has nothing left to send, follow or close, and each of its paths is one more way a payment could be paid twice.

## Options

1. Keep the old sender behind its switch for one more release.
2. Delete the sender, its actions and the requests of the cutover from payment-service in 0.23.0, and leave what banking-service and money-service hold for it to a later change.
3. Delete all of it in the three services at once.

## Decision

Option 2.

**What is deleted from payment-service**

- The run that quoted, recorded, sent, asked about and settled a payout of one payment, with its worker `settle`, the gauge `jaypay_settlement_payouts_to_handle`, the four alerts on its situations and `PAYOUT_PROCESSING_ALERT_SECONDS` and `PAYOUT_UNANSWERED_REVIEW_SECONDS`.
- The six actions of the staff on a payout, ask again, new attempt, the two acknowledgements and the two closes, with `POST /payment/finish-settlement`, and the half of settle again that sent a payout.
- The closure of the old payouts, its read, the preview, the forecast and the handover of a payout. They were added during 0.23.0 and are in no release.
- The switches `PAYMENT_PREPARE_PAYOUTS` and `PAYMENT_DESIGNATE_PAYOUT_ACCOUNTS`. The batches and the first payout account are what the service does.
- The states `PROCESSING` and `NEEDS_REVIEW` of a payout, which no kept row can have, and the reasons of an unpaid payment that only an open payout of the old sender gave.

**What stays**

- `old_payout` and the reads of it in the lists, the exports, the reports, the reconciliation of each merchant and the check against the ledger. The three old tables stay until 0.24.0, decision 0322.
- The routes of banking-service and money-service for the old sender: the two closures, what a transfer proves, the handover at the ledger and the single grant. No request of 0.23.0 reaches them. They leave with the code of those services.

**Six judgments**

- **The seed of the payout accounts stays, and only its switch goes.** A merchant that a release before 0.23.0 admitted has no row of a first payout account, and the seed is the only way it gets one without naming an account itself. `POST /payment/payout-accounts/seed` and its preview are always on.
- **banking-service no longer refuses a designation while the old sender is open.** The check made a merchant wait for the closure, and the request that closes went with the cutover. On a database that began with 0.23.0 nobody could close, and every designation would be refused for good. The refusal of a transfer of the old sender once it is closed stays, and so does the rule of `BANKING_PREPARE_PAYOUTS` for who may ask for a transfer.
- **The list of the unpaid payments no longer joins the payouts of the old sender.** `payoutId` and `payoutStatus` are gone from the answer and the export. A paid payment in 0.23.0 has no payout of the old sender, because a start refuses a database where one has, so the join could only answer null.
- **Settle again stays, without its send.** `POST /settlement/unpaid-payments/{paymentId}/settle-again` is the one way out of the hold `ENTRY_NOT_POSTABLE` under the batches, because every run leaves such a payment out until a person says that the defect is fixed. Only the sender of 0.22.0 wrote that hold: a run of the batches keeps the same answer of the ledger as `LEDGER_REFUSED` and asks again in each run, as it did before this decision. Under the batches it moves no money: it clears `payment.settlement_hold`, writes the row `SETTLE_AGAIN` of `review_action` and answers the payment as `PAID`, and the next run quotes the payment again. What went is the send that followed under the old sender. Without the route a payment held that way would have ended only with a later release or a hand in the database, a state nobody could bring to its end.
- **A payment another release quoted is named, not taken.** The image of 0.22.0 was run on a database of 0.23.0: beside a banking-service of 0.23.0 it quotes a payment and records its payout in the ledger, the bank receives nothing, and the payment stays `PAID` and quoted without the mark of the batches. A start reads no payment after the payouts were kept, and no batch takes a quote it did not write. The list of the unpaid payments names it `PAYOUT_QUOTED_OUTSIDE_THE_BATCHES`, by the exact opposite of what a batch takes, so a payment of 0.23.0 cannot be named so, and the alert on a payout past due carries the reason. No new alert and no refusal of a start. Nothing hands the payment to a batch, because only the bank can say whether a transfer of 0.22.0 left.
- **The routes of the approval ledger stay.** The requests of before are records of who asked and who approved, and the staff still read them. A closing of a payout that waited when 0.22.0 stopped can be approved: it executes nothing and ends as overtaken with `NOT_IN_REVIEW`.

## What we gave up

- A payment that is settled again is not paid at once any more. It waits for the next run and for the batch of its merchant, at the earliest the next banking day.
- Nothing in 0.23.0 closes the old sender at the bank or the single grant at the ledger. After a restore of one of those databases to before its closure the row is missing, and only the absence of a sender holds.
- A payment 0.22.0 cannot pay, such as one whose account the bank refuses, is handed over by the commit `dc5714fa9262d6055d16a29fc2fceb93e1cbfd02` before the upgrade and by no release, see [the runbook](../../../runbooks/old-payouts-before-0-23-0.md#a-payment-0220-cannot-pay).
- An environment that ran a candidate of 0.23.0 and has a handover that was asked and not taken, or refused, cannot be finished by a release.
- banking-service and money-service carry routes that nothing calls until they are cleaned up.
- A payment named `PAYOUT_QUOTED_OUTSIDE_THE_BATCHES` is paid by no release until the owner decides on a request that hands it over.

## Links

- [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073)
- [The states](../../../flow-states.md#settlement-and-payout), [the runbook of what stays](../../../runbooks/payouts-by-batch.md), [the old payouts before 0.23.0](../../../runbooks/old-payouts-before-0-23-0.md), [the limits](../../../limitations.md#payment-service)
