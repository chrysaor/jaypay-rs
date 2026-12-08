# Two approvals of one checkout session at the same moment could answer 500

## What happened

`approvals_at_the_same_moment_take_the_price_once` of payment-service failed on 2026-12-08 in the backend tests of a branch that does not change payments, and again in 3 of 9 runs alone. One of its 16 approvals of one checkout session got 500 where every one of them expects 200 with the same payment. The price was taken once, so no money was wrong, but a payer who pressed the button twice could see an error for a payment that went through.

## Cause

The store claims a payment with `INSERT INTO payment ... ON CONFLICT (request_id) DO NOTHING`, so a second request with the same request id finds the row of the first. Since [#290](https://github.com/chrysaor/jaypay-rs/issues/290), which is on `develop` and in no release, a trigger gives the row the order id of its checkout session, and `(franchise_id, order_id)` is unique. `ON CONFLICT (request_id)` names one index, and PostgreSQL answers only a conflict on that index without an error. When two inserts are in flight together, the second can meet the row of the first in the index of the order id, waits for it, and ends with `23505` once the first commits. The store answered that as a failure of the database.

## Fix

The claim says `ON CONFLICT DO NOTHING`, which takes a conflict on any unique index of `payment` as "already claimed". The store then reads the payment by its request id as before.

The failure was reproduced first: the store printed its failure, and the failing run showed `23505` on `payment_of_order`. With the fix the test passed 20 runs in a row, where 3 of 9 failed before.

## Why the checks missed it

The two inserts must be in flight within the same few milliseconds. The test starts 16 approvals behind a barrier and still passed most runs, the runs of the PR that added the order id among them. The tests of the unique index sent the requests one after the other.

## What changed so it is caught next time

The same test catches it, about one run in three. The two other statements with `ON CONFLICT (request_id)` insert into `payout`, which has no second unique index. An insert with `ON CONFLICT (column)` into a table that has another unique index is the pattern to look for when a unique index is added.

## What an operator does with a cluster that ran the code

Nothing. No row is wrong: the approval that got 500 changed nothing, and the same request answers the payment.
