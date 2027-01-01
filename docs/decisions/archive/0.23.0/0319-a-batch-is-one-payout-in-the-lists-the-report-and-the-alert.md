# 0319. A batch is one payout in the lists, the report and the alert

## Release

0.23.0

## Status

accepted

## Context

With `PAYMENT_PREPARE_PAYOUTS` on, a merchant is paid once a banking day by one transfer for many payments, [0291](0291-a-merchant-is-paid-once-a-banking-day-by-one-transfer-for-many-payments.md). Its record is a row of `payout_batch`. Everything that shows a payout read `payout`, or the claimed preparation of one payment that [0289](0289-the-lists-of-the-payouts-show-a-prepared-payout-beside-one-of-the-old-sender.md) made room for and that nothing writes any more. So a merchant and the staff would have seen no payout from the day of the switch, the sales report would have said that nothing was paid out, and `PaidPaymentNotPaidOut`, which fires an hour after a payment, would have fired for every normal payment.

## Options

For what one row of a list is:

- One row for each payment of a batch, as 0289 had it. A batch of 10,000 payments fills 50 pages, the amounts are not the ones on the bank statement of the merchant, and a payment that came back and went out again is in the list twice.
- One row for each batch, with the number of its payments.

For a batch that paid nothing, because it was not sent or was cancelled:

- Show it to everyone with its status.
- Show it to the staff and not to the merchant.

For money that came back, in the sales report:

- Count the batch on its day and take the amount off on the day of the return. The return has no day in payment-service, only its number.
- Leave a batch that came back out.

For the alert:

- A second alert for the batches beside the old one.
- The same alert on the time since the payout was due.

## Decision

The second of each.

A batch is one item of `GET /settlement/payouts`, its export and `GET /merchants/{merchantId}/payouts`. It takes the place of the claimed preparation, whose fields `prepared` and `accountRegistration` and whose mark `prepared-<paymentId>` no release had. The batches come first, by their id, which grows with time, and then the payouts of the old sender by `payoutId`, so each part has the order of its own key and a page can end anywhere. The mark is `batch-<id>` or the number of a payout as before. [The contract](../../../api-contract.md#get-settlementpayouts) has the status of each outcome. The old rows stay as they are.

The merchant does not see a batch that was not sent or was cancelled, because no money left and its payments go into the next one. It sees a refused one, because it may have to name another account. A batch that came back stays `PAID` with `returned`, and the batch that pays the money again is a row of its own, so the payouts that are paid and not returned add up to what the merchant received.

The sales report copies six columns of `payout_batch` and counts the batches with the outcome `MOVED` and no `return_number`, on the day of the outcome. Payment migration `0082` grants those columns to `clickhouse_payment`, which reads named columns only. A payment is paid out by the old sender or by a batch and never by both, [0305](0305-a-handover-is-marked-at-the-payment-before-the-ledger-is-asked.md), and a payout that was handed over has no attempt that moved money, so the two parts of the sum share no money.

payment-service serves `jaypay_settlement_most_overdue_payout_seconds{reason}`. A payout is due when its payment was paid, which is the old meaning, or, with the switch on, at 09:00 of its payout day by the same calendar the batches use. When the holidays of the year are not listed it is due at once, so the alert fires rather than stays silent. `PaidPaymentNotPaidOut` compares it with the same hour.

A payment that was handed over and waits in a batch has the reason `PAYOUT_UNCONFIRMED` and no longer the refusal of its old attempt. This is a reason in a list and decides nothing.

## What we gave up

- The list is in order of time within the batches and within the old payouts, not across them.
- A day of the sales report can go down when the bank sends a batch of that day back.
- The merchant list names the first 100 payments of a batch. The rest are in the list of its payments.
- A batch shows no bank, no account number and no code of a refusal, because payment-service keeps none.
- The dashboard of the flows shows the time past due in place of the age.
- The new gauge comes from the new payment-service only. While an instance of the release before runs alone, the alert has nothing to compare.

## When to decide again

When the old sender and its table are deleted, so that the mark can be one id, or when a merchant asks for the payments of a batch beyond the first 100.

## Links

- [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073)
- [The payouts of the settlement](../../../api-contract.md#get-settlementpayouts)
- [The gauges of the unpaid payments](../../../runbooks/payout-stop.md)
