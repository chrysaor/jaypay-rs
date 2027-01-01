# A paid out payment showed nothing left to refund

## What happened

`refundableAmount` of `GET /merchants/{merchantId}/payments`, "Left to refund" in the console of the merchant, was 0 for every `SETTLED` payment, although payment-service took a refund of it. A merchant that trusted the screen would tell its customer that nothing could be given back. No money moved wrongly, because a refund request does not read the shown value. The API contract was wrong the other way too: it said 0 once a payout had started, while a `PAID` payment with a started payout showed all that was left. It was found while the payment and its payout were read apart for #291.

## Cause

The list had its own rule: what is left while the payment waits for its payout, 0 otherwise. That matched the refunds of decision 0070, which were taken only before the payout. Decision 0072 added refunds after the payout, also for 0.15.0. It changed the judgment of a request and left the rule of the list, and the sentence of the flow states about who can refund what, as they were.

## Fix

`Payment::refundable` is what is left of a payment the customer paid and 0 for any other, and the list and the judgment of a refund request both call it. The record of a refused request keeps the amount it kept before.

## Why the checks missed it

The tests of refunds after a payout asked for the refund without reading the list first. The one test that read the list of a paid out payment expected 0, and the record of the answers of payments of every kind wrote down what the code answered, also where the refund of the same payment was then taken.

## What changed so it is caught next time

A test in `tests/refunds.rs` reads the list before the payout, in a batch, paid out and returned by the bank, and then asks for a refund of the shown amount and of 1 won more.
