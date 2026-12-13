# A sweep test deadlocked on the helper that moves requests back

## What happened

On 2026-12-13 CI failed `sweeps_and_repeats_of_an_unconfirmed_transfer_at_once_land_it_once` in `backend/services/remittance-service/tests/invariants.rs` on [#599](https://github.com/chrysaor/jaypay-rs/pull/599), a PR that changes only two Dockerfiles, [#605](https://github.com/chrysaor/jaypay-rs/issues/605). PostgreSQL ended a statement of the test support with `40P01`, `deadlock detected`, in a cycle of three processes, and one sweep of the same run answered `StoreFailed`.

## Cause

`Remittance::sweep` in `tests/support/mod.rs` runs `UPDATE remittance SET requested_at = ...` on every row before it calls the sweep of the service, so that a step back of the VM clock does not hide the request. The test starts eight sweeps and eight repeats of the request at the same moment, so eight of those updates of the whole table ran at once.

An update of the whole table locks the rows in the order in which its scan meets the versions its snapshot sees. The sweep of the service updates one row in between and writes its new version at another place of the table. Two updates of the helper whose snapshots are from before and after that write meet the same rows in different orders, and each waits for a row the other holds. This order of events is a reading of the PostgreSQL rules and of the error, which names tuples and transactions but not statements. It was not traced row by row.

The update of every row came with [#214](https://github.com/chrysaor/jaypay-rs/pull/214) on 2026-12-06, with one second. [#594](https://github.com/chrysaor/jaypay-rs/pull/594) changed only the interval to 30 seconds, and the tests sweep with a wait of 0, so the interval does not change which rows a sweep takes. The issue names #594 as the cause, and the measurement does not support that: with the rounds of the test raised from 5 to 150 and no other change, the helper with one second deadlocked in 2 of 10 runs, and the helper with 30 seconds in 1 of 13.

The service is not part of the cycle. Each statement of its sweep changes one row and commits on its own, and `sweep_next` chooses its row with `FOR UPDATE SKIP LOCKED`, so no statement of the service waits for a row while it holds another. The `StoreFailed` has the same origin, by reading and not by reproduction: each connection of the pool sets `lock_timeout` to one second, which is also the time PostgreSQL waits before it looks for a deadlock, so a statement of the service that waited for a row one of the stuck updates held was cancelled. None of the three local failures showed a `StoreFailed`.

## Fix

- `Remittance` in the test support holds a `tokio::sync::Mutex`, and `requested` takes it before it begins its transaction and keeps it until the commit. One update of the whole table runs at a time. The sweeps of the service still run at once, which is what the test is about.
- One update of the whole table beside the statements of the service cannot deadlock: a cycle needs two sessions that each hold a row and wait for another, and the service never waits while it holds one. The helper keeps `lock_timeout = 0`, so it waits for a row of the service for as long as it takes.
- The move of 30 seconds and `clock_steps_back` of #594 are unchanged.
- With 150 rounds the test passed 40 of 40 runs after the fix, against 3 failures in 23 runs before it. As the test is written, with 5 rounds, it passed 10 of 10 runs before the fix and 5 of 5 after it. The 150 rounds were a measurement and are not kept.

Production is not changed.

## Why the checks missed it

The deadlock needs an update of the service to land between the snapshots of two updates of the helper, in the five rounds of one test. As the test is written, ten local runs in a row passed before the fix. #214 and #594 each ran the files that sweep five times, which is far too few for a failure this rare, and neither asked what happens when the helper itself runs several times at once.

## What changed so it is caught next time

No check was added. A statement that changes every row of a table, in a helper that concurrent tasks call, is the pattern to look for. The helper of payment-service, `requests_grow_half_a_minute_older`, runs the same update without a mutex. `sweeps_and_repeats_of_a_lost_payment_at_once_debit_it_once` in its `tests/payments.rs` calls it from eight tasks at once, on a database that holds one payment, and two updates of one row cannot wait for each other in a cycle. A test that does the same on a table of several payments needs the same mutex first. A failure rate under one in ten is measured by raising the rounds of the test, not by five more runs.
