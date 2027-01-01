# Payments in review

`PaymentWaitsForAPerson` fires while one of two lists of the Reviews page of the admin console has a payment. Refresh the page: the alert ends by itself up to half a minute after both lists are empty.

| List | Gauge | Why a payment is there |
| --- | --- | --- |
| Payments | `jaypay_payment_sweeps_given_up` | money-service never said whether the payer was debited, and the sweep no longer asks |
| Payments paid despite a close | `jaypay_payment_paid_despite_close` | A staff member started to close the payment and the debit was applied all the same |

What each state means is in [flow states](../flow-states.md#payment).

## The sweep gave up on a payment

1. Check that money-service answers. While it does not, no action ends the payment.
2. Try the payment again when the customer still wants to pay. Void the debit and close it when not.
3. When the list says that a close did not finish, close it again. Trying it again takes the close back.

## A payment was paid despite a close

The payer was debited once, the ledger agrees and the merchant is paid as for any payment. What is open is whether the payment should stand.

1. Read on the list who asked for the close, why and under which reference, and ask that person or the customer when it is not clear.
2. When the payment should not stand, refund it. No page of the admin console sends the refund, so send it through the gateway with the role operator, or let the merchant refund it from its console:

   ```
   POST /api/payment/payments/<paymentId>/refunds
   Idempotency-Key: <a new UUID>

   {"amount": <what is left>, "reason": "REQUESTED_BY_CUSTOMER", "memo": "<why>", "reference": "<the case>"}
   ```

   See [the request](../api-contract.md#post-paymentspaymentidrefunds) and [the controls of a merchant](refund-controls.md). The payment leaves the list once refunds that succeeded add up to its price.
3. A refund that is refused, covers a part or has not finished leaves the payment on the list, which shows what was given back. Ask for the rest, or end it with step 4.
4. When the payment should stand, or the part that was refunded is all the customer gets, choose Keep the payment as paid with a reason and a reference. That moves no money and cannot be taken back. A refund can still be asked for afterwards.

The acknowledgements are kept: `SELECT payment_id, status_before, reason_code, reason, reference, staff, acted_at FROM review_action WHERE action = 'ACKNOWLEDGE_PAID_DESPITE_CLOSE' ORDER BY action_id`.
