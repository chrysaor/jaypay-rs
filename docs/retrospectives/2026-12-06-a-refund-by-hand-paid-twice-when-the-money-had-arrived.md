# A refund by hand paid twice when the money had arrived

## What happened

A refund by hand of a remittance in the review list refunded the sender although the receiver already had the money. It took a credit of money-service, or a bank transfer of banking-service, that was applied while its answer was lost, a sweep that gave up, and an operator who refunded. The property test of [#250](https://github.com/chrysaor/jaypay-rs/issues/250) found it for a member and for a bank account: the invariant "a remittance never both reaches its receiver and is refunded" broke. Nothing in production data was affected: the bug was found by a test, and the bank is a fake one.

## Cause

`act_on_review` of remittance-service refused a refund only while the remittance was `REQUESTED`. For a `DEBITED` or `TRANSFERRING` remittance it moved the row to `REFUNDING` and refunded. Nothing told it whether the credit or the transfer had been applied, and no route of money-service or banking-service answered that for a request id. A call that was still on its way could also be applied after the refund.

## Fix

The refund voids the request id of the credit or of the transfer first, at the service that would apply it, and refunds only once that service answers that the id is void, decision [0055](../decisions/archive/0051-0100/0055-a-refund-by-hand-voids-the-credit-or-the-transfer-first.md). The test `a_refund_by_hand_of_a_remittance_whose_credit_was_applied_is_refused_and_the_remittance_is_completed` of `tests/reviews.rs` failed before the change with `left: 200`, `right: 409` and the body of a remittance that was `REFUNDED`.

## Why the checks missed it

- Every test of the refund by hand in `tests/reviews.rs` and `tests/failpoints.rs` reached the review list with a money-service that answered 500 and applied nothing. None had a credit that was applied with its answer lost.
- The property test of `tests/orders_of_events.rs` did not draw a refund by hand in its orders. The order that paid twice ran in a test of its own that expected the invariant to break, and `docs/services.md` listed it as a known limitation.

## What changed so it is caught next time

- `tests/orders_of_events.rs` draws the refund by hand in its orders, with a process that dies around the void and around the commit, and voids that are not answered or lose their answer. Its stand-ins void as money-service and banking-service do.
- `tests/reviews.rs` refunds a remittance whose credit was applied, sends a credit and a transfer after the refund, refunds a transfer the bank may have been asked about, and refunds while the void gets no answer.
- `tests/voids.rs` of money-service and of banking-service send a void and the request it voids at once, 50 times, and check that exactly one of them wins.

## What an operator does with a cluster that ran the code

A remittance that was refunded by hand before this change may have reached its receiver as well. Compare the rows of `review_action` with the action `REFUND` against the `wallet_change` row `remittance-<remittanceId>-increase` of money-service and the `bank_transfer` row `remittance-<remittanceId>-transfer` of banking-service: a row with the status `SUCCEEDED` next to a refund is an amount that was paid twice.
