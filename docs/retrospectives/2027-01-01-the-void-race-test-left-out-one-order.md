# The test of a void and a transfer at once left out one order

## What happened

CI failed on `main` at d9a3de64, a commit that changes documents only. `a_void_and_a_new_transfer_at_once_end_with_exactly_one_of_them` of banking-service got 200 with the status `FAILED` for a transfer that was voided, and expected 500.

## Cause

The two requests have three orders and the test knew two. The third is a void that arrives after the transfer stored its row and before it asked the bank. The void cancels that row, the transfer reads it and answers 200 with `FAILED`, as `a_stored_transfer_the_bank_was_never_asked_about_is_voided_and_never_sent` already expects. In the run that failed the void answered `VOIDED`, so the service was right.

## Fix

The test reads which request stored the row. A row with the account and the amount of the transfer means 200 and `FAILED`, a row of the void alone means 500. Both still need that nothing was sent and that the row is `CANCELLED`.

## Why the checks missed it

The third order needs the void to land between two statements of the transfer. It did not happen in the runs before.

## What changed so it is caught next time

The test accepts each order only with its own stored row, so an answer that does not fit the row fails.
