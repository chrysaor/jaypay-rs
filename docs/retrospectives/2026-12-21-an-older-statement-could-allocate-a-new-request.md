# An older statement could allocate a new request

## What happened

In tests for [#687](https://github.com/chrysaor/jaypay-rs/issues/687), two workers allocated different requests for the same bank account, currency and day. The worker using revision 1 could store a new allocation both after revision 2 committed and while it was waiting to commit.

## Cause

The uniqueness checks covered requests, bank transactions and ledger lines. The two requests shared none of those identities.

## Fix

Take a transaction advisory lock for the account, currency and statement day before claiming the request. Under `READ COMMITTED`, a later query checks for a committed higher revision after any lock wait. Roll back a new stale allocation. An exact retry still returns the saved result.

## Why the checks missed it

The existing tests for revisions reused a request or bank transaction. They exercised uniqueness without exposing the case with disjoint identities.

## What changed so it is caught next time

The regression tests use separate connection pools to cover a late request and an overlapping request. In the overlap case, the test observes the lock wait before the newer allocation commits and checks that the older request is rejected afterward.

## What an operator does with a cluster that ran the code

The allocation adapter is exercised by tests. Before connecting it to a live caller, require every writer to take the same lock, verify freshness against a trusted statement inventory and measure the revision lookup to establish its index needs. The guard compares revisions against committed allocations only.
