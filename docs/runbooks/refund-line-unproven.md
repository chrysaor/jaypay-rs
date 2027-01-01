# Refund line unproven

money-service keeps one row of `payout_obligation` for the payout of a payment, with the debit that backs it, written in the transaction that records the payout of a batch. A refund of a payment is recorded as one after the payout when that row names the debit and the merchant of the refund, and as one before it when the ledger holds neither the row nor a payout of the payment.

Since 0.24.0 money-service proves no payout that was recorded before the obligations. `money-migrate` refuses a database that still holds one with `OLD_PAYOUT_WITHOUT_AN_OBLIGATION` and changes nothing, see [decision 0333](../decisions/0333-the-proof-of-old-obligations-and-the-refund-without-a-wallet-are-removed.md). Start money-service 0.23.0 on that database, which proves them, and follow [the runbook of 0.23.0](https://github.com/chrysaor/jaypay-rs/blob/v0.23.0/docs/runbooks/payout-obligation-unproven.md) for those it keeps apart.

## A refund the ledger cannot place

`RefundLineUnproven` fires while a row of `refund_line_unproven` is open: a refund that answered 500 because the ledger does not prove whether the payout of its payment is recorded under the debit the refund names. The refund stays `REQUESTED` on payment-service, no money moves for it on either side, and `RefundNotRecorded` follows. The row leaves when the refund is recorded or refused for good.

1. Read the rows: `SELECT entry_key, payment_id, reason, seen_at FROM refund_line_unproven ORDER BY seen_at`.
2. Read the obligation and the payout of the payment: `SELECT debit_request_id, merchant_id, provenance FROM payout_obligation WHERE payment_id = $1`, `SELECT account_type, account_owner, amount FROM ledger_line WHERE entry_key = 'payout:' || $1` and the debit in `wallet_change` under the request id `payment-<paymentId>-decrease`.
3. `DEBIT_OF_ANOTHER_OBLIGATION` means the obligation of the payment names another debit or merchant than the refund, or the debit of the refund backs the payout of another payment. Report it with the refund and both payments and leave the refund `REQUESTED`.
4. `PAYOUT_WITHOUT_AN_OBLIGATION` means the ledger holds the entry `payout:<paymentId>` and no obligation for it. The migration of 0.24.0 refuses a database with such an entry and nothing of 0.24.0 writes one, so the row was written around the service or the obligation was removed. Nothing corrects the ledger yet, see [#34](https://github.com/chrysaor/jaypay-rs/issues/34). Report it with the entry and the debit and leave the refund `REQUESTED`.
5. Any other reason was kept by 0.23.0 for a payout recorded before the obligations. Report it with the row.

## A refund recorded on the other side

`RefundLineAskedOtherwise` fires for an hour after `jaypay_refund_lines_asked_otherwise` grew. Read the refunds: `SELECT entry_key, payment_id, asked_after_payout, after_payout FROM payment_refund WHERE asked_after_payout <> after_payout`.

- Asked as after, recorded before: a payout had started on payment-service and the ledger had not recorded it. payment-service drops the quote and the next run pays what is left. Check the payment: one held with `LEDGER_REFUSED` had a quote the ledger answered as recorded, an attempt at the bank or an earlier refund kept as one after the payout, and one that is `SETTLED` was paid out without a payout in the ledger. payment-service logs an error with the payment and the refund for both. Report it. The next run asks the ledger for it again by itself, so stop the payouts of the merchant, see [the stop](payout-stop.md), until the ledger and payment-service agree on the payout.
- Asked as before, recorded after: the ledger holds a payout payment-service did not start. payment-service holds the payment with `LEDGER_REFUSED` when it is not settled and logs an error with the payment and the refund. Report it with the payment.
- A payment whose quote is kept while a refund of it is recorded as one before the payout no longer agrees with the ledger, so the reconciliation of the merchant opens a mismatch and no new payout entry of that merchant is recorded until a person settles it.
