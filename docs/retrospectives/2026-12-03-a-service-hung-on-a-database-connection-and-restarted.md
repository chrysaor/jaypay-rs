# A service hung on a connection to its database and restarted

## What happened

On 2026-12-03 the local cluster was started from nothing six times. In three of those starts one service restarted once: money-service of development and event-flow-service of production in one start, payment-service of production in another. `make k8s-up` and `make k8s-smoke` passed every time, because Kubernetes started the container again.

The first two were only seen in the restart count, after the cluster was gone. The third was read from the terminated container:

```
WARN  The database does not answer yet, trying again   failure="Connection refused (os error 111)"   12:25:12
ERROR payment-service stopped   error="error communicating with database: Operation timed out (os error 110)"   12:27:27
```

The container ran for 2 minutes 15 seconds and its startup probe failed in that time.

## Cause

Decision [0025](../decisions/archive/0001-0050/0025-a-service-waits-30-seconds-for-its-database-at-the-start.md) makes a service try its database once a second for 30 seconds. The second attempt of payment-service got no answer at all: while the cluster starts, a connection to the Service of PostgreSQL can be dropped instead of refused. The attempt had no time limit of its own, so it waited for the kernel to give up, 135 seconds. By then the 30 seconds were over, and the failure ended the start.

So the wait of 30 seconds held only for a database that refuses. One that stays silent stretched a single attempt past the whole wait.

## Fix

Each attempt at the start gets 2 seconds. An attempt without an answer is given up, logged as the same WARN line and tried again until the 30 seconds are over. After that the start ends with an I/O failure, as before.

## Why the checks missed it

The test of the wait used a port that nothing listens on, which refuses at once. No test had a database that takes a connection and says nothing.

Nothing printed a restart. `make k8s-up` waits until every Application is healthy, and a container that restarted once is healthy. The reason of a restart lives in the terminated container and was gone with `make k8s-down`.

## What changed so it is caught next time

- `backend/libs/common/tests/database_start.rs` has a database that takes connections and stays silent, once for a while and once for good. Without the limit the first of the two never ends.
- `make k8s-up` and `make k8s-smoke` end with a line for every container that restarted, with the reason, the exit code and the times of its last run, and the last five lines of its log. `scripts/k8s.sh restarts` prints the same on a running cluster.
