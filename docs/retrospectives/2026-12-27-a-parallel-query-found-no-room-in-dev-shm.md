# A parallel query found no room in /dev/shm

## What happened

During a load of 160 top-ups a second on the local cluster, with about 206,000 entries in the ledger, one scheduled reconciliation of money-service of 53 did not end. PostgreSQL answered `could not resize shared memory segment "/PostgreSQL.3060545148" to 8388608 bytes: No space left on device`, three times in one statement. money-service recorded the run as `FAILED` and `INCOMPLETE` with this failure, and the run of the next minute passed. No money state was wrong. See [the measurement](../load.md#top-ups-on-a-ledger-of-300000-entries-measured-on-2026-12-27).

## Cause

A parallel query of PostgreSQL shares its hash tables between its processes in segments of `/dev/shm`. A container starts with 64 MiB there, in Compose and in a pod alike, and neither `compose.yaml` nor the dependency chart set another size. The reconciliation, the cash pass and the sums of the bank balance read the whole ledger with parallel hash joins, so the room they need grows with the ledger and with the statements that run at once.

A PostgreSQL 18.7 of the image of the stack in a container of 1 GiB showed it on a table of 3 million rows, with `work_mem` at its 4 MB: of four statements at once with a parallel hash join and a hash aggregate, two failed with this error at 64 MiB, and all four passed at 256 MiB.

## Fix

PostgreSQL gets 256 MiB at `/dev/shm`: `shm_size` in [compose.yaml](../../infra/docker/compose.yaml), and a memory volume with that `sizeLimit` from `sharedMemory` in [the dependency chart](../../deploy/charts/dependency/templates/postgres.yaml) for `local`, `dev` and `prod`. The other way, no parallel workers for the reconciliation, would have left the cash pass and every later query with the same limit.

What `/dev/shm` holds counts against the memory limit of 1 GiB. It holds something only while a parallel query runs, and [the system reference](../system-reference.md#database-connections) says how the size was chosen. An environment with its databases outside the cluster has no such pod.

## Why the checks missed it

No test and no run of `make load` before this one had a ledger large enough for a parallel plan while several of these statements ran at once. On a small table PostgreSQL plans no parallel query, so the 64 MiB were never asked for. `make verify` compared the memory limit of the pod with Compose and not the shared memory.

## What changed so it is caught next time

`make verify STEPS=charts` fails when `compose.yaml` sets no `shm_size` for PostgreSQL, when a rendered PostgreSQL of an environment mounts no memory volume with a `sizeLimit` at `/dev/shm`, when the two sizes differ, or when the size is more than half of the memory limit, `shared_memory_of_postgres` in `scripts/verify/check-deploy.py`. It failed with four problems before the fix.
