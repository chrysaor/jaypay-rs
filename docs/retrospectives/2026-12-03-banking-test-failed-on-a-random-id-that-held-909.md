# A banking-service test failed when a random id held the digits of its account number

## What happened

On 2026-12-03 `make verify` failed on a branch that does not touch banking-service. `a_rollback_whose_refund_the_bank_refuses_finishes_refused_and_tells_the_operator` in `backend/services/banking-service/tests/recharge.rs` panicked at its last line, and the run before it and the run after it passed. See [#100](https://github.com/chrysaor/jaypay-rs/issues/100).

## Cause

The test charges the account `909`, lets the bank refuse the refund and ends with `assert!(!log.contains("909"))`, to prove that the account number is not logged. The captured log also holds the recharge id, a UUID that the test draws at random, and the time of each line with six decimals. The id of the failed run was `03861935-42dc-4f73-919a-b909…`.

A UUID holds a given run of three hex digits in about 0.7% of the draws, and a six-digit fraction holds it in about 0.4%, so the assertion failed about once in a hundred runs with nothing wrong in the service.

With the id set to `03861935-42dc-4f73-919a-b90912345678` the test failed every time, and with the account number changed it passed with that same id.

## Why the checks missed it

The test came with banking-service on 2026-12-01 and passed in every run until this one. A new test is run five times before the push, which does not show a failure of one in a hundred.

## Fix

- The account number of the test is `909-909-909009`. A UUID has four characters between two dashes and a timestamp has no dash after its date, so neither can hold it.

`backend/services/payment-service/tests/settlement.rs` asserts that a flow step holds neither `100-1` nor `200-2`. A flow step has no random id, and its time cannot hold a dash between digits other than in its date, so it stays as it is.

## What changed so it is caught next time

- A test that asserts a value is absent from text which also holds random ids or times uses a value that those cannot form.
