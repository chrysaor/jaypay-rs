# Payout obligation unproven

money-service keeps one row of `payout_obligation` for the payout of a payment, with the debit that backs it. A payout recorded before the table existed gets its row from a worker, which looks at it once, or from the record of a refund of its payment, and only when the ledger proves it. `PayoutObligationUnproven` fires while a row of `payout_obligation_unproven` is open. [observability.md](../observability.md) lists the reasons.

## What waits

- The payout keeps its entry, and [`POST /ledger/payout-batches/payouts`](../api-contract.md#post-ledgerpayout-batchespayouts) answers `PAYOUT_RECORDED_OTHERWISE` for its payment, so no batch pays it again.
- A refund of the payment answers 500 and stays `REQUESTED` on payment-service, because the ledger does not say whether it is before or after the payout. A row of `refund_line_unproven` keeps it, and `RefundLineUnproven` and `RefundNotRecorded` follow.
- No money moves for the refund on either side until the payout is proved.

## What to do

1. Read the rows: `SELECT entry_key, reason, seen_at FROM payout_obligation_unproven ORDER BY seen_at`.
2. Read the lines and the command of the payout: `SELECT account_type, account_owner, amount FROM ledger_line WHERE entry_key = $1` and `SELECT operation, fingerprint FROM ledger_command WHERE entry_key = $1`.
3. Find the debit of the payment in `wallet_change` under the request id `payment-<paymentId>-decrease`, its payer and its merchant.
4. When the debit exists and backs this payout, nothing proves it by itself: no request for a payout proves one since 0.23.0, see [decision 0325](../decisions/archive/0.23.0/0325-a-merchant-is-paid-by-batch-and-in-no-other-way.md), and the worker does not look at the entry again. Only the record of a refund of the payment under that debit proves the payout and removes the row. Report it with the entry, the reason and the debit, and leave the row.
5. When the reason is `DEBIT_OF_ANOTHER_OBLIGATION` or the debit is that of another payment, two payouts claim one debit. Nothing corrects the ledger yet, see [#34](https://github.com/chrysaor/jaypay-rs/issues/34). Report it with both keys and leave the refund `REQUESTED`.

## A refund the ledger cannot place

`RefundLineUnproven` fires while a row of `refund_line_unproven` is open: a refund that answered 500 because the ledger does not prove whether the payout of its payment is recorded under the debit the refund names. The row leaves when the refund is recorded or refused for good.

1. Read the rows: `SELECT entry_key, payment_id, reason, seen_at FROM refund_line_unproven ORDER BY seen_at`.
2. Read the obligation and the payout of the payment: `SELECT debit_request_id, merchant_id, provenance FROM payout_obligation WHERE payment_id = $1` and the steps above for the entry `payout:<paymentId>`.
3. `DEBIT_OF_ANOTHER_OBLIGATION` means the obligation of the payment names another debit or merchant than the refund, or the debit of the refund backs the payout of another payment. Report it with the refund and both payments and leave the refund `REQUESTED`.
4. Any other reason is that of a payout recorded before the obligations. Once that payout is proved, as in the steps above, the sweep of payment-service asks the refund again and it is recorded as one after the payout.

## A refund recorded on the other side

`RefundLineAskedOtherwise` fires for an hour after `jaypay_refund_lines_asked_otherwise` grew. Read the refunds: `SELECT entry_key, payment_id, asked_after_payout, after_payout FROM payment_refund WHERE asked_after_payout <> after_payout`.

- Asked as after, recorded before: a payout had started on payment-service and the ledger had not recorded it. payment-service drops the quote and the next run pays what is left. Check the payment: one held with `LEDGER_REFUSED` had a quote the ledger answered as recorded, an attempt at the bank or an earlier refund kept as one after the payout, and one that is `SETTLED` was paid out without a payout in the ledger. payment-service logs an error with the payment and the refund for both. Report it. The next run asks the ledger for it again by itself, so stop the payouts of the merchant, see [the stop](payout-stop.md), until the ledger and payment-service agree on the payout.
- Asked as before, recorded after: the ledger holds a payout payment-service did not start. payment-service holds the payment with `LEDGER_REFUSED` when it is not settled and logs an error with the payment and the refund. Report it with the payment.
- A payment whose quote is kept while a refund of it is recorded as one before the payout no longer agrees with the ledger, so the reconciliation of the merchant opens a mismatch and no new payout entry of that merchant is recorded until a person settles it.
