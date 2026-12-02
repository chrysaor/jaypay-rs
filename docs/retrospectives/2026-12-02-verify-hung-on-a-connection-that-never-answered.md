# make verify hung for ten hours on a connection that never answered

## What happened

On 2026-12-01 a run of `make verify` on the developer machine stopped printing at `test the_java_service_starts_on_a_database_rust_migrated_and_rust_starts_again_on_what_java_left has been running for over 60 seconds` in `money-query-service/tests/java_schema.rs`, and was found still waiting ten hours later. A second test process, of `money-service/tests/wallets.rs`, had been waiting for thirteen hours beside it. Nothing reached `develop`, but the agent that ran the gate waited on it until it was stopped.

## Cause

The test starts PostgreSQL in a container and then asks it for a connection in a loop, with `PgConnection::connect`. That call has no time limit.

The process of the hung test held one established TCP connection to the published port of its container, and every one of its threads was parked. PostgreSQL in that container had counted no session before the one that asked it, and its database held no table, so the migration that follows the loop never ran. The connection was accepted on the host and never reached PostgreSQL in the colima VM, and the first attempt of the loop waited on it for good.

A listener that accepts and never answers reproduces it: `PgConnection::connect` was still waiting when it was cut off after 20 seconds.

Why the port of the VM accepted a connection that it did not pass on is not known.

The second process was not a new fault. The session that wrote the wallets of money-service had started it on purpose, with the balance check taken out of the statement and its output in a file named `hang.log`, to reproduce a hang that was fixed the same evening in `concurrently` of the test support: the command is in the record of that session eight seconds before the container of the process started, and the log of that PostgreSQL held the violations of `wallet_balance_not_negative` that only the removed check allows. The process was never stopped. It had ended before its threads could be sampled, so this rests on the record and the times.

A third hang showed while the gate of this fix ran: a test of durably-outbox waited on a `Notify` because the clock of the VM had stepped back between its publish and its claim. That one is [#61](https://github.com/chrysaor/jaypay-rs/issues/61).

## Why the checks missed it

A test that waits is not a test that fails. `cargo test` has no time limit of its own, so `make verify` waited with it and never printed `FAILED`.

## Fix

- Each attempt of the loop in the test support of the seven services and of `common` gives up after 2 seconds, and the loop tries again as it does after a refused connection.
- The `backend` step of `make verify` runs `cargo test` through `scripts/deadline.py`, which stops it and everything it started after `VERIFY_TEST_DEADLINE` seconds, 1800 when unset, and fails the step.

## What changed so it is caught next time

- A test that hangs for any reason now ends in `FAILED: backend` with the name of the test in the lines above it, instead of a gate that never ends.
- The containers of a stopped test stay, because Testcontainers removes them when the test ends. `docker ps` shows them, and they are removed by name.
- A session that starts a process in the background to reproduce a fault stops it, and removes its containers by name, before it ends.
