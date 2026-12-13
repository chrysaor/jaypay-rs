# The tests of the pending accounts failed when the clock of the Docker VM stepped back

## What happened

`cargo test -p membership-service` failed once on 2026-12-12 on the developer machine, in `tests/pending_accounts.rs`. `the_same_email_signing_up_again_goes_on_with_the_pending_member_and_its_new_values` found 0 checks where it expected 2, and `the_check_waits_for_a_sign_up_that_may_still_run_and_gives_up_after_its_attempts` found 0 members given up where it expected 1. Three more runs of the file passed.

## Cause

The check of the pending accounts takes a member whose `account_pending_since` is at or before `now()` of the database less the wait. Four tests ran it with a wait of 0, so the check took a member only when the clock of the database had not moved back since the sign-up. The Docker VM (colima) sets its clock to the host, and its kernel log held `Time jumped backwards` 18 times. When that step falls between the sign-up and the checks of a test, the member is in the future for the check and it takes nobody. Both tests ran in the same binary at the same moment, which is why they failed together.

This is the fourth failure from that clock, after [the saga tests](2026-12-01-saga-tests-failed-when-the-vm-clock-stepped-back.md), [the durably tests](2026-12-02-durably-tests-hung-when-the-vm-clock-stepped-back.md) and [the sweep tests](2026-12-06-sweep-tests-failed-when-the-vm-clock-stepped-back.md).

## Fix

The four checks with a wait of 0 go through one function of the test file, which moves `account_pending_since` of every pending member one minute back before it checks. A new test puts the start of the wait two seconds after the clock of the database and expects the check to count one attempt. It failed with 0 attempts, the number of the first failure, before the change. The file passed five runs after it.

Production is not changed. Its wait is minutes, so a step back delays a check by at most one run.

## Why the checks missed it

The failure needs a clock step inside a window of a few milliseconds, and GitHub's runners do not step their clock, so CI never met it. The retrospective of 2026-12-06 searched for `< now()` with a wait that a test sets to 0 and found two sweeps. This comparison is written `<= now()`, so that search did not find it.

## What changed so it is caught next time

The new test. A search for every comparison with `now()` of the database, whatever its operator, found more than twenty in six services. [#539](https://github.com/chrysaor/jaypay-rs/issues/539) reads each of them for a test that needs the clock to move forward.

## What an operator does with a cluster that ran the code

Nothing. Only tests changed.
