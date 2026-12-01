# The saga tests failed when the clock of the Docker VM stepped back

## What happened

While the top-up saga of money-service was written for [#53](https://github.com/chrysaor/jaypay-rs/issues/53), tests in `tests/recharge_saga.rs` failed now and then on the developer machine: a step that the test had just made due was not taken, and the saga had not moved when the test looked. A second kind of failure came from `tests/wallet_recharged.rs`, where the Kafka container did not start with `address already in use`. Neither reached `develop`.

## Cause

The tests run PostgreSQL in containers on a colima VM, and the journal of that VM held `Time jumped backwards` at the times of the failures. A new outbox row gets `available_at DEFAULT now()`, and the test helpers moved time on with `SET available_at = now()` and `SET lease_until = now()`. When the clock stepped back between that statement and the next claim, the row was due in the future of the claim's `now()`, so the claim found nothing and the helper returned early. A test that pushes `available_at` 200 ms into the future gave the same failure message.

The Kafka test picked a host port that the kernel may also hand out as an ephemeral port, so another container or connection could hold it.

## Why the checks missed it

Nothing was merged with the fault, so no check missed it. It showed only when the tests were repeated, which the rule for new tests asks for, and only on a machine whose VM clock steps back.

## Fix

- The test helpers of money-service move time to `now() - interval '1 minute'` instead of `now()`, and set every outbox row that was not tried yet to the past before each step.
- The six statements with the same pattern in the tests of durably-outbox, durably-deadline and durably-saga changed the same way.
- The Kafka test picks its port from 20000 to 29999, outside the ephemeral range of Linux, and starts again on another port, up to five times, when the port is taken.

## What changed so it is caught next time

- A test that makes a row due now writes a time in the past, not `now()`.
- Tests in the durably crates that publish a message and expect the next `run_once` to claim it still rely on the clock not stepping back between the two. They did not fail in the repeated runs and are left as they are.
