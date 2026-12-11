# Four more tests relied on the clock of the database moving forward

## What happened

No test failed. [#538](https://github.com/chrysaor/jaypay-rs/issues/538) was the fourth failure from the clock of the Docker VM stepping back, and each fix before it had searched for one pattern. On 2026-12-12 every comparison with `now()` of the database was read, in six services and the shared library, for a test that needs the clock to move forward between writing a row and reading it. Four did, and one of them was also wrong outside the tests.

## Cause

A row gets a time from `now()` of the database, and a later statement takes the row when that time is at or before `now()`. When the clock steps back between the two, the row is in the future and the statement takes nothing.

| Comparison | What relied on the clock | What changed |
| --- | --- | --- |
| money-query-service, `tried_at <= now() - try_again_after` | `tests/support/mod.rs` runs with a wait of 0, and `tests/region_total.rs` adds what waits right after a try | The five rounds go through one function that moves `tried_at` a minute back. A new test |
| money-service, `opened_at <= now() - olderThanSeconds` | `GET /ledger/open-items` and `GET /ledger/clearing/direct-top-ups` compared also at 0, the default, so a list right after an entry could leave it out, in a test and for a person | 0 no longer compares, and `ageSeconds` is at least 0. A new test |
| payment-service, `last_tried_at <= now() - retry_after` of the refund sweep | `tests/refunds.rs` sweeps with a wait of 0 right after a try, in two tests | The sweeps move `last_tried_at` a minute back first. A new test |
| payment-service, `next_attempt_at <= now()` of the webhook deliveries | `next_attempt_at` defaults to `now()`, and `tests/webhooks.rs` delivers right after the dispatch | The deliveries of the tests move what is due within five seconds a minute back, which leaves a retry, 30 seconds ahead, where it is. A new test |

Each new test puts the time of the row after the clock of the database and failed before its change.

The other comparisons need no change:

| Comparison | Why no test relies on the clock |
| --- | --- |
| banking-service, `sending_until <= now()` | A new transfer has `sending_until` of NULL, and the tests that let a send run out set it a minute back |
| banking-service, `until > now()` of a statement hold of the pretend bank | A step back keeps a hold longer, and the tests end a hold by deleting it |
| `approval_book`, `requested_at < now() - wait` | The wait is days in every test, and the test of the expiry sets `requested_at` eight days back |
| money-service, `lease_until > now()` of late work | The tests set the lease a minute forward or back |
| payment-service, `requested_at < now() - retry_after` of the payment sweep, and the same of remittance-service | The sweeps of the tests move `requested_at` a second back, from the retrospective of 2026-12-06 |
| payment-service, `expires_at <= now()` of a checkout session | The session lasts 15 minutes, and the tests of the expiry set it a second back |
| payment-service, `negative_balance_since`, `unanswered_since`, `requested_at` of a payout | The waits are hours or days, and the tests move the columns back by more |
| payment-service, `checked_at + every <= now()` of the merchant reconciliation | The interval is an hour, and the tests set `checked_at` back by the seconds they name |
| payment-service, `requested_at > now() - interval '24 hours'` of the daily limits | A step back counts a row more, never less |
| payment-service, `lease_until < now()` of the webhook deliveries | The lease is 60 seconds, and the tests set it an hour back |
| remittance-service, `bank_processing_since` and `bank_unreached_since` | The wait is an hour, and the tests move the columns two hours back |

## Fix

The four changes of the first table. The three test files passed five runs each after them.

## Why the checks missed it

A failure needs a clock step inside a window of a few milliseconds, and GitHub's runners do not step their clock. The open items of money-service had no test with an entry later than the clock.

## What changed so it is caught next time

The four new tests. A test that wants a row due now gives it a time in the past.

## What an operator does with a cluster that ran the code

Nothing. A list of open items without `olderThanSeconds` that left out an entry of the same moment shows it on the next read.
