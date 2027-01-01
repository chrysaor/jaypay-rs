# Refund controls and approval

Staff control the refunds of each merchant, and a refund over the limit of a day of its merchant waits for an operator who did not ask for it. Decision [0073](../decisions/archive/0.15.0/0073-refunds-are-controlled-for-each-merchant-and-over-the-limit-of-a-day-wait-for-another-operator.md).

- `GET /merchants/{merchantId}/refund-controls` answers `refundsEnabled`, `dailyAmountLimit` and `dailyCountLimit` to staff and to the merchant itself, as `GET /merchants/{merchantId}` does. A merchant without a row of `merchant_refund_control` answers `true`, `null` and `null`, refunds on and no limit.
- `PUT /merchants/{merchantId}/refund-controls` takes `refundsEnabled`, `dailyAmountLimit`, null or a whole number of won from 0 to 1000000000000, `dailyCountLimit`, null or a whole number from 0 to 100000, and a reason as the ask about a payout does, `reasonCode`, `reason` and `reference`. Only staff send it, and a request without `X-JayPay-Staff` answers 403 `STAFF_NOT_NAMED`. A bad value answers 400 `INVALID_REFUND_CONTROLS`. In one transaction it changes `merchant_refund_control` and writes a row of `merchant_refund_control_change` with the values before and after, `changed_by` `STAFF`, `staff`, `reason_code`, `reason` and `reference`, which a trigger keeps from being changed or deleted.
- `GET /merchants/{merchantId}/refund-controls/changes` lists those rows for staff, newest first, with `size` and `before` as the payments of a merchant, and answers 403 `STAFF_NOT_NAMED` to anyone else.
- A merchant whose refunds are off has each refund of its API key refused as `REFUNDS_DISABLED`. Staff still refund.
- Under the lock `merchant-refund-limit:<merchantId>`, taken only while a limit is set, the request sums the refunds of the merchant that are `REQUESTED`, `SUCCEEDED` or `NO_WALLET_TO_RECEIVE` and were asked in the last 24 hours, by the key or by staff. A refund that would pass `dailyCountLimit` or `dailyAmountLimit` is taken as `AWAITING_APPROVAL` with `approvalReason` `DAILY_COUNT_LIMIT` or `DAILY_AMOUNT_LIMIT`, holds what is refundable and the payouts as a `REQUESTED` one does, and is not sent to the ledger. Refunds sent at once never pass a limit, because the lock orders them.
- `POST /settlement/refunds/{refundId}/approve` makes an `AWAITING_APPROVAL` refund `REQUESTED` and sends it to the ledger, and `.../refuse` makes it `REFUSED` with `REFUSED_BY_APPROVER` and gives the amount back to what is refundable. Each takes a reason as the ask about a payout does and, in the transaction of the change, writes a row of `refund_approval` with the refund, the payment, the merchant, the amount, the requester, the decision and the staff member, which a trigger keeps from being changed or deleted. A refund in another state answers 409 `REFUND_NOT_WAITING`. The operator who asked for the refund cannot approve it, which answers 409 `REFUND_APPROVER_IS_REQUESTER`. One operator approves, whatever the amount, until [#34](https://github.com/chrysaor/jaypay-rs/issues/34).
- A refund that a merchant may no longer ask for, after the window or past the refunds of a payment, and a refund to a payer without a wallet, are handled by an operator with evidence. Staff send such a refund with `reference`, up to 200 characters, which the refund keeps, and without it it is refused as `REFUND_EVIDENCE_REQUIRED`. A `reference` over 200 characters answers 400 `INVALID_REFERENCE`. Asking again about or closing a `NO_WALLET_TO_RECEIVE` refund without `reference` answers 409 `REFUND_EVIDENCE_REQUIRED` and changes nothing.
- The merchant sees the refunds staff asked for with `requester` and `reference` null, so no operator name reaches it. Staff see both.
- The migration `0015` adds the tables `merchant_refund_control`, `merchant_refund_control_change` and `refund_approval`, the columns `reference` and `approval_reason` of `refund`, the index `refund_of_merchant_by_time` and `scopes` of `merchant_api_key`, with a default of every scope. The release before runs on it, because it reads none of them and every new column may be null or has a default.
- Each refund is a flow of type `REFUND` under `refund-<refundId>`, with the steps `REFUND_REQUESTED` and `PAYER_REFUNDED`.
- The migration `0012` adds the totals and `payout_started_at` to `payment`, the table `refund` and `refund_id` to `review_action`. The release before runs on it, because it reads none of them.

## A refund that was sent before the ledger decided its side

payment-service logs `REFUND_SENT_BEFORE_THE_TURN` with the ids at its start and on each sweep, and `RefundNotRecorded` fires while the refund is `REQUESTED`. The refund was sent to money-service on the side payment-service chose, and no answer was kept. payment-service does not send it again, because asked the other way it is a different request about the same entry. Decision [0214](../decisions/archive/0.22.0/0214-payment-service-sends-a-refund-only-by-the-ledger-and-does-not-start-on-a-database-that-was-not-turned-to-it.md).

While it is open, its payment is not paid out unless the payout had started, and no new payout of the merchant starts when `after_payout` is true. Asking again answers 409 `REFUND_NOT_WAITING`.

1. Find the refunds in the database of payment-service. The log names 20 at most:

   ```sql
   SELECT refund_id, payment_id, merchant_id, payer_id, amount, fee_back, after_payout, refund_status,
          line_mode, ledger_attempts, requested_at, concat('refund:', payment_id, ':', refund_id) AS entry
   FROM refund
   WHERE refund_status IN ('REQUESTED', 'NO_WALLET_TO_RECEIVE')
     AND ledger_attempts > 0 AND line_mode IS DISTINCT FROM 'LEDGER'
   ORDER BY refund_id;
   ```

2. Look for the entry of each in the database of money-service, with its `entry` from the first query as `$1`:

   ```sql
   SELECT entry_key, merchant_id, payer_id, amount, fee, after_payout, recorded_at
   FROM payment_refund WHERE entry_key = $1;
   SELECT account_type, account_owner, amount FROM ledger_line WHERE entry_key = $1;
   ```

3. A row means that the payer has the money back. Compare the merchant, the payer, `amount`, `fee` with `fee_back`, and `after_payout`. No row means that the ledger did not record the refund by the time of the query.
4. A refund is `NO_WALLET_TO_RECEIVE` only because a money-service of 0.22.0 answered that its payer is not valid. money-service of this release takes the refund whatever the state of the payer, decision [0277](../decisions/archive/0.23.0/0277-the-ledger-takes-money-that-comes-back-whatever-the-state-of-the-member.md), and nothing asks again by itself: ask again with `POST /settlement/refunds/{refundId}/ask-again` and a `reference`, and the refund ends `SUCCEEDED`. Close one that has no entry with `POST /settlement/refunds/{refundId}/close` and a `reference` only when the payer is not to get the money. It becomes `REFUSED` and `review_action` keeps the reason and the reference: `REFUND_CLOSE_STARTED` before the ledger is asked and `REFUND_CLOSE` once it is closed. The close first makes the refund void in the ledger. It answers 409 `REFUND_IN_THE_LEDGER` for one that has an entry, which the check of the payments also reports, see [a refund differs](payments-against-the-ledger.md#a-refund-differs): go to step 6 with it, and do not request a new refund, which would pay the payer twice. It answers 503 `REFUND_NOT_VOIDED` while the ledger does not answer: close it again later.
5. Nothing in this release ends a refund that is `REQUESTED`, with an entry or without one: it has no route for it, and there is no tested statement that changes it. Do not write one during an incident, and do not refund the payer another way while an entry may exist. The refund stays open and the payouts it holds wait. payment-service 0.21.0 sends it to `POST /ledger/refunds`, which money-service of this release does not have: it answers 404, nothing is recorded and the refund stays `REQUESTED`, decision [0237](../decisions/archive/0.22.0/0237-money-service-drops-the-route-on-which-a-caller-chose-the-side-of-a-refund.md). A money-service 0.21.x records it only while `SELECT by_ledger_since FROM refund_line_authority` in its database is null, and otherwise answers 503. Do not go back to it for that: this release does not set that time, so a null there does not say that the ledger decided no refund.
   `RefundNotRecorded` keeps firing for it, so look at the age of the other `REQUESTED` refunds by hand until it is gone.
6. Keep the results of both queries, the time they were read and who read them in the record of the incident, and hand the refund to the developers with it. Nothing in the database keeps this evidence for a `REQUESTED` refund.
