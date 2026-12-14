# A bank balance test timed out while it filled the ledger

## What happened

On 2026-12-14 `backend-tests (money, money-service)` failed on [#621](https://github.com/chrysaor/jaypay-rs/pull/621), which changes only the frontend. `a_comparison_that_does_not_read_the_ledger_in_time_is_kept_as_not_compared_and_tried_again` in `tests/bank_balance.rs` stopped at the call that fills the ledger with `57014`, `canceling statement due to statement timeout`, in the check of a foreign key on `ledger_entry`. The comparison it tests never ran. [#623](https://github.com/chrysaor/jaypay-rs/issues/623).

## Cause

The test writes 100000 entries and 200000 lines through `Books::sql`, which runs on the pool of the service. That pool sets `statement_timeout` to 10 seconds, the limit of `jaypay_common::database::STATEMENT`, which is meant for the queries of the service. Each line checks its foreign key on `ledger_entry`, and on a runner that also ran the other backend jobs one insert took longer than 10 seconds. A session limit of 300 milliseconds fails the test the same way at the same line on a laptop.

## Fix

`Books::sql_without_time_limit` runs its statements in one transaction that sets `statement_timeout` to 0 with `SET LOCAL`, so the limit is lifted for the setup only, and the test fills the ledger with it. The comparison under test still runs under its own limit of 1 millisecond. With a session limit of 300 milliseconds the test passes, and the ten tests of `bank_balance.rs` passed five runs in a row.

## Why the checks missed it

The setup fits inside 10 seconds on a laptop and on a quiet runner, where the test had passed until then. Only a runner busy with the other three jobs of the backend tests stretched it past the limit, and nothing measured how long the setup of a test takes.

## What changed so it is caught next time

One other test of the backend writes as much in its setup: the export above the row limit in `payment-service/tests/exports.rs` writes 50,000 rows, and it now writes them without the limit too. The next largest writes 5,000. A test that fills a table with that much data writes it with `sql_without_time_limit` or a transaction of its own that sets `statement_timeout`, so the limit of the service only bounds what the test is about.
