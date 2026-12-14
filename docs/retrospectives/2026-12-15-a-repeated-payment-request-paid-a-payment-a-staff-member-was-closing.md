# A repeated payment request paid a payment a staff member was closing

## What happened

On 2026-12-15, while the owner walked through the close of a payment in review, a question about the moment before the void showed a gap ([#656](https://github.com/chrysaor/jaypay-rs/issues/656)). A staff member closes a payment the sweep gave up on. payment-service writes a `CLOSE` row with the outcome `STARTED` and then asks money-service to void the debit. When the process stopped between the two, or money-service did not answer the void, the payment stayed `REQUESTED`. A repeat of the request of the customer with the same request id then sent the debit again, money-service applied it, and the payment ended `PAID`. No user reported it.

## Cause

`request` resumed every payment that was still `REQUESTED`, without looking at `review_action`. Nothing read the `CLOSE` rows of a payment that was not concluded, so the decision of the staff member was not part of the state the request read. Money stayed consistent: the debit was applied once and the payment matched the ledger. The order of decisions did not: a later request of the customer overturned the close, and the `STARTED` row never got an outcome that a person could find.

## Fix

When the last `RETRY` or `CLOSE` row of a `REQUESTED` payment is a `CLOSE`, `request` answers 409 `PAYMENT_BEING_CLOSED` and does not call money-service. A second close finishes the close, and a retry by a staff member writes a `RETRY` row, which lets the request call money-service again. `GET /payment/reviews` says in `lastError` that the close did not finish. The failpoint `review-before-void` stops a close between its first row and the void, and `a_close_that_dies_before_its_void_keeps_a_repeated_request_from_paying_until_a_second_close_ends_it` uses it. `a_repeated_request_does_not_pay_a_payment_whose_close_did_not_finish_and_the_list_says_so` failed before the change, and both passed five runs after it.

## Why the checks missed it

The tests of the close covered each answer of money-service and a second close, and the failpoint tests covered a retry that dies at each of its points, but none repeated the request of the customer after a close that did not finish. The close had no failpoint between its first row and the void.

## What changed so it is caught next time

The two tests above, and a third that a retry by a staff member after such a close still lets the request pay. A new action of a person on a payment that is not concluded is checked against the repeat of the request of the customer, the other path that moves the same payment.

## What an operator does with a cluster that ran the code

Look for closes that did not finish and whose payment was paid later: a payment that is `PAID` whose last `CLOSE` row of `review_action` has the outcome `STARTED` or `VOID_NOT_CONFIRMED`. Each is a payment the customer paid after a staff member started to close it. Check the reason of the close, and refund the payment when the close was meant to stop it.
