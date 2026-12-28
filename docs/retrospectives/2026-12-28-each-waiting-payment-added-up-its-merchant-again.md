# Each waiting payment added up its merchant again

## What happened

The reads that find the payments to settle took a time that grew with the square of the payments a merchant has waiting. A measurement found it on 2026-12-28, while the payout of a whole day at once was prepared, [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073). On a table of 2,000,000 payments, one merchant with about 10,000 waiting payments and one refund after a payout made the read take 57 to 75 seconds. `DATABASE_STATEMENT_MS` ends a statement after 10 seconds, and settlement would then have paid no merchant at all, because it is one read for all of them. No environment held that many payments, and no result was wrong.

## Cause

A merchant is not paid while it owes more for refunds after its payouts than its waiting payments are worth. That is one fact of a merchant, and the condition asked it for each payment: it added up the waiting payments, the refunds and everything kept back from earlier payouts of the merchant again for every row. The list of unpaid payments and the payments of a merchant in the merchant console used the same condition. A merchant without a refund after a payout was never added up, so the reads stayed fast until the first such refund.

## Fix

A read now finds the negative merchants once and looks each payment up among them. It reads what was kept back from earlier payouts only for a merchant whose refunds are above its waiting payments, because what was kept back only makes the debt smaller. The payments of one merchant ask once about that merchant. The rule did not change, no index or migration was added, and the start of a payout still decides under its lock. The same read takes 1.1 to 1.2 seconds.

## Why the checks missed it

The tests have a few payments for each merchant, where adding up again costs nothing. No test looked at how much a read reads.

## What changed so it is caught next time

`tests/negative_balance_of_a_read.rs` runs in `make verify`. It counts the payments PostgreSQL read for each of the six reads with 400 waiting payments, and failed on the old condition with 320,400 where it allows 2,000. It also compares every read with the old condition, kept in the test, on payments made from eight seeds and at the exact won where a merchant becomes negative.

The start of one payout still reads the whole history of its merchant under the lock, once for each payment. The test does not cover that.
