# The read of the merchants compared each payout with every other one

## What happened

While a run that pays merchants by batch was measured, `GET /ledger/merchants` of money-service passed its limit of 10 seconds with 10,000 new payouts in the ledger. A run pays nobody without that answer. No release turned the batches on, but settlement reads the same route before it pays, so it could stop in the same way.

## Cause

The read built a list of the payouts, one of what each sent and one of what each still has open, and joined the three. PostgreSQL has no statistics of such lists and guesses their size from the tables. When the guess was a few rows, it joined the lists by comparing every row with every other one. That happened in two cases that were reproduced:

- The tables had no statistics of the new payouts.
- PostgreSQL kept one plan for all parameters of the prepared statement, as it may after some calls. The plan made for one call took 0.13 seconds on the same rows.

`ANALYZE` hid the second case too, because PostgreSQL plans again after it.

## Fix

The read groups the lines by payout and by merchant in one pass each. It joins only the merchants of the page with one row for each merchant. On a test database without an index on the lines it took:

| Payouts | Before | After |
| --- | --- | --- |
| 16,000 of one merchant, without statistics | over 10 s | 0.14 s |
| 48,000 of 20,000 merchants | 3.9 s | 0.6 s |
| 160,000 of 20,000 merchants | 0.8 s to over 10 s | 1.3 s to 1.7 s |

Both gave the same answer for six pages of random ledgers. Where PostgreSQL guessed well the old read was faster. The time still grows with all payouts of the ledger, see [the limits](../limitations.md).

## Why the checks missed it

The tests of the read have a few payouts and call it once or twice on a connection. The read is slow only with many payouts.

## What changed so it is caught next time

`answers_for_many_payouts_with_a_plan_made_for_no_payment_in_particular` reads 20,000 payouts with the plan that is kept, by `plan_cache_mode`, and failed before the fix.
