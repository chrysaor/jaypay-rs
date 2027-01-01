# A lock timeout ended a receivable approval

## What happened

During the isolated [merchant receivables exercise](../decisions/archive/0.23.0/0254-review-merchant-receivables-before-posting.md), the approval worker could end an approved request when another transaction held payout control. No production action was available.

## Cause

The first version returned the same outcome for a changed balance and an unavailable lock. The worker interpreted both as proof that the approval no longer applied. A replica without the synthetic bank evidence could reach the same conclusion.

## Fix

Leave the approval retryable when the lock or evidence is temporarily unavailable. After acquiring the lock, check the approved snapshot against the current balances and revisions. A changed snapshot still requires fresh review.

## Why the checks missed it

The direct action tests checked the amount and whether a posting existed. They did not check how the approval worker handled the result. A first contention test also held the control for the full command deadline and could block a background reconciliation long enough to change the revision. The revised test shortens only the contending caller's deadline and uses the normal one on retry.

## Prevention

Run the [approval recovery test](../../backend/services/money-service/tests/payment_refunds.rs) with a second replica and the real approval book. Check the worker outcome and the final receivable after retry.
