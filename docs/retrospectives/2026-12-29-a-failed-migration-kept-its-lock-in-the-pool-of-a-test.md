# A failed migration kept its lock in the pool of a test

## What happened

`the_fence_that_waits_too_long_for_a_worker_fails_whole_and_runs_again_after_it` of money-service failed now and then with `55P03`, a lock that was not given in time. On `main` it passed in CI. On a developer machine it failed once in five runs.

## Cause

The test lets a migration fail and then runs it again. `sqlx` takes an advisory lock of the session before the migrations and gives it back only after they all succeeded. The failed run used a connection of the shared pool, so the connection went back to the pool with the lock. When the second run was given another connection, it waited for a lock that an idle connection kept.

## Fix

The run that has to fail opens a connection of its own and closes it. The lock ends with the session. With another connection kept busy, so that the second run cannot get the first one back, the old test failed three times of three and the new one passed.

## Why the checks missed it

Which connection the pool gives depends on the order in which two of them come back. Most runs got the one with the lock, and a session may take its own lock again.

## What changed so it is caught next time

No check was added. Migrations of a deployment are not affected: they run in a process that ends after a failure, and the lock ends with it.
