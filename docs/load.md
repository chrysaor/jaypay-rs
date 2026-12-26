# Load

How many top-ups, payments and remittances a second the Compose stack completes, and what stops each first. The numbers are a baseline: a change of a limit or of the architecture is measured against them with the same command.

## The tool

`make load` runs `scripts/stack/load.py` against a stack that `make up` started. It signs members up through the gateway, as `make traffic` does, and starts one flow at a fixed rate for a fixed time. A request starts at its time whether the ones before it were answered or not, so a stack that falls behind cannot slow the load down. The rate goes up step by step and the run stops after the first step the stack does not follow.

| Argument of `LOAD_ARGS` | Default | Meaning |
| --- | --- | --- |
| `--scenario` | `top_up` | `top_up`, `payment` or `remittance` |
| `--rates` | `2,5,10,20,40,80` | The requests started a second, one step for each |
| `--step-seconds` | 60 | How long a step starts requests |
| `--members` | 40 | The customers the requests are spread over |
| `--every-step` | off | Go on after a step the stack did not follow |
| `--stack` | `compose` | `compose`, or `kubernetes` for [the local cluster](#on-the-local-cluster) |
| `--out` | `build/load` | Where `load-<scenario>-<run>.json` and `.txt` are written |

For each step it reports the requests completed a second within the step, the 50th, 95th and 99th percentile of the time of a request, how many failed, how many were left unfinished, and how many were not taken, which are the requests that left no record, with the answers they got. A step is followed when at least 95 % of the rate completed in time and nothing failed, stayed open or was not taken.

- A top-up is completed when its saga ended and the wallet change is `SUCCEEDED`. Its time is `ended_at - started_at` of `outlast_saga`, read from PostgreSQL after the step, so it is the time from the stored request to the wallet and leaves out the way through the gateway.
- A payment and a remittance between two members are completed by their answer, and their time is the time of the request at the client.

For each step it also collects what was busy, and names it when it crossed a line:

| What | Where it is read | Named when |
| --- | --- | --- |
| Connection pool of a service | `db_pool_connections_pending`, `db_pool_timeouts` in Prometheus | Two callers waited at once, or one got no connection |
| CPU of a container | `docker stats`, every three seconds | 90 % of its cores |
| Memory of a container | `docker stats`, `memory.events`, the restart count | 95 % of its limit, a killed process, or a restart |
| Senders of the outbox of money-service | `jaypay_outbox_messages` in Prometheus | More messages waited than five seconds of requests |
| Oldest open transaction of a database | `db_oldest_transaction_seconds` in Prometheus | Open for 30 seconds |
| PostgreSQL | `pg_stat_database`, `pg_stat_user_tables` | Reported, not judged: commits a second of each database, dead rows of `outlast_outbox` |
| Connections of PostgreSQL | `pg_stat_activity` in one statement every 250 ms: the count of the connections of each database by state and wait event, and the age of the oldest transaction | Reported: what the connections that were not idle did most. Named when no sample came for a second, which is a PostgreSQL that did not answer |
| I/O, WAL and checkpoints of PostgreSQL | `pg_stat_io`, `pg_stat_wal`, `pg_stat_checkpointer`, before and after the step | Reported, not judged |
| Memory of a service and of PostgreSQL | `memory.current`, `memory.stat`, `memory.peak` and `memory.events` of the cgroup of its container, every 250 ms | The memory reached the limit or the kernel killed a process, with the peak and how much of it was anonymous memory, files, the kernel and sockets |
| Pressure of the virtual machine | `/proc/pressure/io`, `cpu` and `memory`, every 250 ms | Reported: the milliseconds some task waited for each during the step |
| Work of a service | `http_work_at_once`, `http_work_refused`, `db_pool_connections_idle`, `db_pool_wait_seconds` in Prometheus | Reported, not judged |
| Reader of the top-up notices | `jaypay_recharge_notice_events_behind`, `jaypay_recharge_notice_oldest_event_age_seconds` in Prometheus, `outlast_projection` before and after the step | Reported: how far behind, what each part applied and failed, and a lease that changed hands |
| Completions of each second | The time each request was completed | Fewer than half of the rate completed in a second: the report names the second and how long it lasted |

The cgroup files and the pressure are read by a container of the PostgreSQL image of the stack with `/sys/fs/cgroup` of the virtual machine mounted read-only, because the images of the services have no shell. The container is named `jaypay-probe-<pid>-<random>`, and the tool removes it with `docker rm -f` when the step ends, also when the step fails or is interrupted. When a second with fewer than half the completions or a silent PostgreSQL was found, the JSON report keeps the samples of PostgreSQL, the pressure and the memory from 5 seconds before it to 5 seconds after it, under `samples.around` of the step. The time of a read of the reader and of a send to Kafka is not measured, [#474](https://github.com/chrysaor/jaypay-rs/issues/474).

With PostgreSQL stopped by `docker pause` for 5 seconds during a step of 160 top-ups a second, the report said `from second 39 for 6 seconds fewer than half completed, 0 in the lowest second` and `PostgreSQL gave no sample from second 39.29 for 5.19 seconds`, and kept 45 samples of PostgreSQL and 62 of the pressure and of each memory around it. The peak of money-service in that run was 21.1 MiB of its 64, read from `memory.peak`.

The time of the claim of an outbox row is not measured, because the stack does not load `pg_stat_statements`.

After the last step it asks `GET /ledger/reconciliation` of money-service. The run fails when the ledger and the wallets differ.

The gateway limits the requests of one address only on Kubernetes, so the numbers below are without a rate limit.

## The measurements

The machine of every measurement: an arm64 Mac with 14 cores, Docker in a VM with 6 cores and 21.5 GiB. Every service ran with one instance and the limits of `infra/docker/compose.yaml`, in a release build, and the client ran on the same machine. After every run the ledger and the wallets agreed: difference 0, no unbalanced entry, no wallet that differs.

## Top-ups, measured on 2026-12-11

A stack on empty volumes, one instance of each service, `make up STACK=top-up`, built with the limit of 64 requests at once, [#468](https://github.com/chrysaor/jaypay-rs/issues/468), and with the notice of a top-up read from the events of its wallet by a relay, [#159](https://github.com/chrysaor/jaypay-rs/issues/159). Two runs of three steps:

| Top-ups a second | Completed a second | p50 | p95 | p99 | Failed | Open | Follows |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 100 | 99.98, 100 | 0.006 s | 0.013 s, 0.011 s | 0.024 s, 0.018 s | 0 | 0 | yes |
| 300 | 299.98, 299.98 | 0.009 s | 0.038 s, 0.034 s | 0.103 s, 0.061 s | 0 | 0 | yes |
| 600 | 389.08, 274.3 | 15.5 s, 27.0 s | 21.3 s, 34.0 s | 21.4 s, 34.4 s | 0 | 0 | no |

money-service was not restarted in either run and refused 83 and 300 requests. The wallets and the ledger agreed after both. The stack follows 300 top-ups a second. The first measurement, of 2026-12-09, followed 160. What stops it at 600 was not looked for.

The traffic generator sends a request that was answered with 503 again, up to three times, 2, 4 and 6 seconds later. A refused request whose later try was taken counts as completed, with the wait in its time, so these numbers are those of a caller that tries again, and a caller that does not would see the refused requests as failures.

### A database that stops for 5 seconds

The same stack at 160 top-ups a second for a minute, with PostgreSQL stopped by `docker pause` for 5 seconds in the middle.

| Build | Runs | Restarts of money-service | Refused with `SERVICE_BUSY` | p99 | Failed | Not taken |
| --- | --- | --- | --- | --- | --- | --- |
| `develop` before the limit | 2 | 3 and 1 | none | 5.62 s, 0.035 s | 15, 0 | 1926, 812 |
| With the limit | 3 | 0 | 892, 895, 900 | 0.60 s, 0.51 s, 0.56 s | 0 | 64, 64, 63 |
| With the limit and the notices from the events | 3 | 0 | 883, 888, 883 | 0.62 s, 0.60 s, 0.64 s | 0 | 64 each |
| With 503 `DATABASE_UNAVAILABLE`, [#471](https://github.com/chrysaor/jaypay-rs/issues/471) | 3 | 0 | not read | 0.66 s, 0.68 s, 0.58 s | 0 | 0 |

The 64 that were not taken are the requests the service worked on when the database stopped. Each waited 3 seconds for a connection and was answered with 500, because the pool was not full, 4 of its 10 connections were in use, and decision 0098 turns the failure into 503 `DATABASE_BUSY` only for a full pool, [#471](https://github.com/chrysaor/jaypay-rs/issues/471). The generator does not send a 500 again. Since #471 the same 64 requests are answered with 503 `DATABASE_UNAVAILABLE`, the generator sends them again, and all 9,600 top-ups of each of three runs were completed, 159.98 a second. None of the 64 left a record: in the run that was counted in the database, 9,536 of 9,600 top-ups were recorded and every one of them had ended as `SUCCEEDED`. Until this run the tool counted a request without a record as open, so the earlier reports show these 64 as unfinished. The memory of money-service was sampled once a second and stayed under 21 MiB with the limit. A sample a second does not see a peak, so the restarts are what the comparison rests on.

## Payments and remittances, measured on 2026-12-09

Measured on `develop` at `7d68b8e`, with 40 customers and 60 seconds a step, and with `jit = off` set by hand in PostgreSQL, which is the configuration of the stack since [#448](https://github.com/chrysaor/jaypay-rs/issues/448). Neither was measured again since.

### Payment

| Started a second | Completed a second | p50 | p95 | p99 | Failed | Unfinished | Follows |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 10 | 10 | 0.01 s | 0.019 s | 0.025 s | 0 | 0 | yes |
| 20 | 20 | 0.009 s | 0.017 s | 0.127 s | 0 | 0 | yes |
| 40 | 40 | 0.008 s | 0.013 s | 0.019 s | 0 | 0 | yes |
| 80 | 79.98 | 0.006 s | 0.011 s | 0.017 s | 0 | 0 | yes |
| 160 | 147.7 | 0.007 s | 0.016 s | 0.051 s | 736 | 0 | no |

The stack follows 80 payments a second. At 160, payment-service reached 99.99 % of its memory limit of 64 MiB and started again, and the 736 requests that failed got no answer while it was away. At 80 a second it already used 85 % of the limit. See [#449](https://github.com/chrysaor/jaypay-rs/issues/449).

### Remittance between two members

| Started a second | Completed a second | p50 | p95 | p99 | Failed | Unfinished | Follows |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 5 | 5 | 0.017 s | 0.037 s | 0.095 s | 0 | 0 | yes |
| 10 | 10 | 0.014 s | 0.031 s | 0.056 s | 0 | 0 | yes |
| 20 | 20 | 0.012 s | 0.018 s | 0.023 s | 0 | 0 | yes |
| 40 | 40 | 0.009 s | 0.015 s | 0.025 s | 0 | 0 | yes |
| 80 | 79.98 | 0.008 s | 0.017 s | 0.036 s | 0 | 0 | yes |
| 160 | 159.97 | 0.009 s | 0.019 s | 0.036 s | 0 | 0 | yes |
| 320 | 173.17 | 0.017 s | 4.726 s | 6.035 s | 8021 | 0 | no |

The stack follows 160 remittances a second. At 320, remittance-service reached 99.94 % of its memory limit of 64 MiB and started again, 717 callers waited for one of its 10 connections and 3,911 got none, and money-service reached 90 % of its limit. The 8,021 requests that failed got no answer. See [#449](https://github.com/chrysaor/jaypay-rs/issues/449).

## On the local cluster

`make load LOAD_ARGS="--stack kubernetes ..."` sends the same load to the cluster that `make k8s-up` started, and reads PostgreSQL and the pods through `kubectl`. The parts that read the answers of the cluster are tested with the answers in `scripts/stack/examples/`, which a cluster gave on 2026-12-26, cut to a few pods and with their identifiers replaced by zeros. `pods-after-a-restart.json` is the same answer with the restarts written in by hand, because no pod was killed for its memory then.

The tool uses the kubeconfig `build/k8s/kubeconfig` and the context `kind-jaypay` in every call, as `scripts/cluster/k8s.sh` does, and never the current context of the operator. Before anything else it reads the server of that context. It starts no load and exits with 2 when the kubeconfig has no such context or when the server is not at a loopback address of this machine.

It then starts a port-forward to the listeners `web`, `admin` and `settlement` of the gateway, to Prometheus and to money-service, and stops them when the run ends. `--web`, `--admin`, `--settlement`, `--prometheus`, `--compose-file` and `--compose-network` are of the Compose stack and are not used. The staff accounts come from `--env-file` or the environment, as on Compose.

| What | Where it is read on the cluster | Where it is in the report |
| --- | --- | --- |
| The clock and the rows of PostgreSQL | `psql` in the pod `postgres-0` by `kubectl exec` | As on Compose |
| CPU and memory of a pod | `cpu.usageNanoCores` and `memory.workingSetBytes` of each pod in `stats/summary` of the kubelet of each node, every three seconds | `evidence.containers` of a step: `cpu` in percent of one core, `cores` and `memory` in percent against the limits of the pod, `memoryBytes` the highest working set. `samples.podSamples` counts the reads and the ones that failed |
| Restarts of a pod | `restartCount` and `lastState.terminated.reason` of its containers, before and after the step | `restarts`, and `oomKilled` when a container that started again was killed for its memory. Either names the pod in the text report |
| Connections of PostgreSQL by address | `pg_stat_activity` grouped by `client_addr`, every second | `samples.connections`: `open` and `busy`, the most connections at once and the most that were not idle, for all and in `byAddress` for each pod, or for its address when no pod of the namespace has it |
| Ledger after the run | `GET /ledger/reconciliation` of money-service through the port-forward, as the gateway, with a token of its service account that lasts 10 minutes | As on Compose |

The pool of a service, the outbox, the oldest transaction and the work of a service come from Prometheus as on Compose. The cgroup files of a container and the pressure of the virtual machine are not read on the cluster, so `samples.memory` and `samples.pressureMs` are empty. A pod without a limit of memory reports `memory` 0, and one without a limit of CPU is measured against the CPUs of the nodes.

The token is read from `kubectl create token` and sent in a header. No command line, log or report holds it.

The gateway of the cluster limits the requests of one address to 300 a minute, and every request of the tool reaches it through one port-forward, so it counts them as one address. The tool waits and sends a request again that got 429, so above 5 requests a second a step is not sent at its rate. The report says so for the step: `throttled` counts the answers of 429, and the text names the step.

### What a run on the cluster showed, on 2026-12-26

On the cluster of `make k8s-up` in a virtual machine of 6 CPUs and 16 GiB, with one replica of each service:

| Run | Result |
| --- | --- |
| Top-ups, payments and remittances at 2 and at 4 a second, 60 seconds each | Every step followed, p95 between 15 and 21 ms, and the ledger agreed with the wallets after each run |
| Top-ups at 6 a second for 40 seconds | Followed, 240 requests and the sign-ins are below the 300 of a minute |
| Top-ups at 10 a second | The gateway answered 429 after about 19 seconds, 34 times in a step of 45 seconds |
| Top-ups at 20 a second for 40 seconds | 414 requests got 429 until the tool gave up |
| A container of remittance-service ended during a step | The report gave `restarts` 1 for its pod and named it |
| Requests to the ready address of Prometheus through a port-forward, a new connection for each, 15 seconds a rate | 20, 50, 100, 200 and 400 a second all answered, p99 at most 7 ms. The port-forward is not what limits a step |

The pods of the services have a limit of memory and none of CPU, so `cores` is the 6 CPUs of the node for each. No pod was killed for its memory, so `oomKilled` was never read as true from a cluster.

## Top-ups on a ledger of 300,000 entries, measured on 2026-12-27

One cluster of `make k8s-up` with empty databases, one build, the virtual machine of 6 CPUs and 16 GiB, one replica of each service, the jobs of wallet-service, payment-service and remittance-service in their own pods, and PostgreSQL with a limit of 1 GiB and `shared_buffers` of 128 MB. The limits of the gateway for `web-api` and `web-identity` were raised on the running cluster for the measurement, with the application controller of Argo CD stopped, and no file of the repository was changed. No step got an answer of 429.

Three runs of `make load LOAD_ARGS="--stack kubernetes --scenario top_up --every-step --step-seconds 180 ..."` followed each other without a restart. Every entry of the ledger came from a top-up of the tool or of the traffic generator of the cluster. No row was written by hand.

| Run | Ledger entries at its start and end | Rates |
| --- | --- | --- |
| Empty | 0 to 79,800 | 40, 80, 160, 160 |
| Fill | 79,800 to 309,875 | 160, eight times |
| Full | 309,875 to 389,162 | 40, 80, 160, 160 |

| Top-ups a second | Ledger | Completed a second | p50 | p95 | p99 | Failed | Open | Follows |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 40 | empty | 39.99 | 0.012 s | 0.016 s | 0.023 s | 0 | 0 | yes |
| 40 | 310,000 | 40 | 0.013 s | 0.024 s | 0.067 s | 0 | 0 | yes |
| 80 | empty | 79.98 | 0.014 s | 0.020 s | 0.028 s | 0 | 0 | yes |
| 80 | 317,000 | 79.98 | 0.018 s | 0.049 s | 0.123 s | 0 | 0 | yes |
| 160 | 22,000 and 51,000 | 160, 159.94 | 0.026 s, 0.027 s | 0.084 s, 0.086 s | 0.671 s, 0.171 s | 0 | 0 | yes |
| 160 | 331,000 and 360,000 | 159.81, 159.93 | 0.055 s, 0.065 s | 0.577 s, 0.470 s | 0.888 s, 0.872 s | 0 | 0 | yes |

The eight steps of the fill, at 160 a second, each 28,800 top-ups further:

| Ledger at the start of the step | 80,000 | 109,000 | 137,000 | 166,000 | 195,000 | 224,000 | 252,000 | 281,000 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Completed a second | 159.99 | 160 | 159.93 | 159.96 | 159.91 | 160 | 159.87 | 159.87 |
| p95 | 0.138 s | 0.136 s | 0.214 s | 0.683 s | 0.220 s | 0.210 s | 0.204 s | 0.508 s |
| p99 | 0.415 s | 0.294 s | 0.376 s | 1.032 s | 0.502 s | 0.379 s | 0.297 s | 0.911 s |

The stack follows 160 top-ups a second on a ledger of 300,000 entries as it does on an empty one. In the 14 steps at 160 a second no top-up failed, stayed open or was not taken, no request was refused, no pool gave no connection, and no container started again. After each of the three runs the ledger and the wallets agreed: difference 0, no unbalanced entry, no wallet that differs. The rate above 160 was not measured, because the CPUs of the virtual machine were waited for during half of the time at 160 a second, `some avg300=50.77` in `/proc/pressure/cpu`.

The time of a top-up grew with the ledger. The median went from 0.026 s to between 0.055 s and 0.065 s and the 95th percentile from 0.085 s to between 0.2 s and 0.7 s. Every part of a top-up took about 1.7 times as long, in wallet-service, banking-service and money-service alike, so no single statement explains it.

### What was measured beside the rate

| What | Up to 80,000 entries | From 80,000 to 389,000 entries |
| --- | --- | --- |
| Messages of the outbox of money-service that waited at the end of a step | 3 to 15 | 3 to 16 |
| Dead rows of `outlast_outbox`, the most in a sample | 9,764 in money, 43,491 in wallet | 9,903 in money, 48,608 in wallet. Autovacuum removed them about every minute |
| The claim of the outbox, its inner `SELECT` under `EXPLAIN (ANALYZE, BUFFERS)` | 0.1 ms to 0.4 ms, 206 to 572 buffers | 0.6 ms to 1.0 ms, 1,252 to 1,278 buffers, by the primary key as before |
| A statement that ran longer than a second, in a sample of every 15 seconds | none | none |
| Pool of money-service, of 10 connections | 4 in use, 1 caller waited | 9 or 10 in use, at most 4 callers waited, none got no connection |
| The reconciliation of every minute, from its start to its end | 12 ms at 6,341 entries, 113 ms at 46,496 | 589 ms at 158,754, 1,069 ms at 273,093, 1,724 ms at 386,877, of a budget of 25 s |
| The sum of the bank lines since the last sum of the bank balance, run by hand | 179 ms at 84,699 | 874 ms at 345,859 |
| The search for pairs of the cash pass | not measured | at most 0.89 s, in 2 of 80 samples of half a second, over 386,709 open items |

The reconciliation, the sum of the bank lines and the cash pass read every row of the day or of the ledger, so their time grows in a straight line with the entries. At 1,724 ms for 387,000 entries the reconciliation reaches its budget between 5 and 6 million.

One scheduled reconciliation of 53 did not end. At 19:05:05 UTC, with about 206,000 entries, PostgreSQL answered `could not resize shared memory segment ... to 8388608 bytes: No space left on device`, three times in one statement. A parallel query takes its shared memory from `/dev/shm`, which is 64 MiB in the pod of PostgreSQL. The run was recorded as `FAILED` and `INCOMPLETE` with this failure, and the run of the next minute passed.

### Where the memory of PostgreSQL stops

The memory of the pod reached its limit of 1 GiB at about 50,000 entries, 9 minutes after the first top-up, and stayed there for the 40 minutes that followed. The kernel counted 202 times at the limit and killed no process. What the 1 GiB held, read from `memory.stat` of the cgroup every 15 seconds:

| Part | MiB at the limit | What it is |
| --- | --- | --- |
| Anonymous memory | 310 to 430 | The private memory of the backends, the same number as the sum of `Pss_Anon` of the processes. 70 backends of the services held 289 MiB, 4.1 MiB each. It follows the number of connections, which the pools limit, and not the size of the ledger |
| Shared memory | 150 to 175 | `shared_buffers` and the segments of parallel queries |
| Files | 540 to 640, with the shared memory in it | The page cache of the files of the databases. The kernel takes it back when the limit is reached |
| Kernel | 65 to 85 | Page tables, 31 to 40 MiB of it |

So the memory does not grow without an end. It stops at the limit, and the part that gives way is the page cache. That is what a larger ledger pays for: the databases held 2.9 GB at the end, 947 MB in wallet, 902 MB in money and 714 MB in event_flow, and about 400 MiB of page cache and 128 MB of `shared_buffers` held them. The kernel took 32.8 million pages back from the pod and read 19.0 million of them from the disk again. At 190,000 entries a backend waited on `IO:DataFileRead` in 3 of 20 samples, and at 320,000 one waited in every sample, each time in the insert into `outlast_inbox` of wallet-service. That table held 2,721,307 rows in 607 MB, seven for a top-up, with identifiers in no order, and wallet-service keeps a row for 30 days.

The tool added to the anonymous memory. `make load --stack kubernetes` left two `psql` processes with an idle connection in the pod of PostgreSQL after every step, 30 after 15 steps, with 52 MiB of private memory. They ended with the cluster. PostgreSQL allows 200 connections, so about 70 steps on one cluster would use them up.

## Payout stops and recovery, measured on 2026-12-27

For [#734](https://github.com/chrysaor/jaypay-rs/issues/734), a local test stopped payouts while the reply to a bank permission request was delayed. The ledger had granted permission for one KRW 5,000 reservation. A second instance retried the request after the stop. Every run kept one reservation and sent no second permission request.

This was a separate experiment on [91ddbd3c](https://github.com/chrysaor/jaypay-rs/commit/91ddbd3c) with temporary timing probes in the [payout tests](../backend/services/money-service/tests/payout_obligations/recovery_grant/dispatch.rs) and disposable PostgreSQL databases on Colima. The probe is outside the tree. `make load` does not reproduce these numbers.

### Stop latency

Alternate 100 runs without an extra lock holder and 100 with a transaction holding a shared lock on the control row. In the latter, wait until PostgreSQL reports a blocked request, then hold the lock for another 25 ms. Times below are milliseconds. The p99 is the value at rank 0.99 times the sample count rounded up in ascending order.

| Measurement | Normal p50 | Normal p99 | Contended p50 | Contended p99 |
| --- | ---: | ---: | ---: | ---: |
| Control row query | 0.2995 | 1.043 | 28.979 | 30.714 |
| Stop commit | 0.5635 | 1.142 | 0.621 | 3.060 |
| Full stop request | 8.913 | 15.306 | 39.2405 | 50.380 |
| Ledger permission handler | 22.509 | 34.583 | 22.8765 | 29.210 |
| Retry by another instance | 9.554 | 16.152 | 10.146 | 13.969 |
| Age of the reservation at inspection | 46.8705 | 65.333 | 78.592 | 103.506 |

Six runs logged more than one lock measurement inside the stop window. The control row figures use 98 normal and 96 contended samples. All other rows use 100 per group.

The commit timer covers the database commit only. The stop request includes the lock wait. The ledger handled the original permission request before the extra transaction blocked the stop. Its timings cannot measure the effect of contention on permission grants. The unresolved amount in each run was the single KRW 5,000 reservation.

### Interruptions and restore

Kill the ledger process five times at each boundary. A trigger pauses the reservation insert or a deferred trigger pauses commit. The third case delays the reply after commit. In all 15 cases the caller treated a lost reply as an instruction to inquire. In the two trigger cases the probe waited for the blocked database session to end before checking the reservation.

| Interruption | Reservations after disconnect | Explicit recovery |
| --- | --- | --- |
| Before commit | 0 | Granted once |
| During commit at the deferred trigger | 1 | Inquiry only |
| After commit before the reply | 1 | Inquiry only |

The commit outcome in the middle row is what this probe observed. Determine the outcome from the ledger after a crash. All cases ended with one bank attempt and no transfer. Recovery after a stop gave no further permission.

Five logical restores of the committed ledger into a new database on the same server took 540 to 598 ms including dump and database creation. Each retained one reservation, refused a new grant and balanced every tested entry by currency. Ten races between two schedulers published one verification round each. The two calls took 44.469 to 73.383 ms together, with a median of 59.799 ms.

This trial establishes no operating limit. Sustained payout load, accumulation of unresolved amounts, crashes around the other commits and reconciliation against bank evidence after a point-in-time restore remain open.

## What is open

- payment-service and remittance-service reach their limit of 64 MiB and start again, at 160 payments and at 320 remittances a second. money-service that had been idle and got 320 top-ups a second at once was killed at 64 MiB in three of about ten runs, and at 256 MiB it held 19 MiB, so what filled its memory is not known, [#449](https://github.com/chrysaor/jaypay-rs/issues/449).
- What stops the top-ups at 600 a second was not looked for. A pool of 30 connections in place of 10 changed nothing at 400 a second, [#450](https://github.com/chrysaor/jaypay-rs/issues/450) and [#461](https://github.com/chrysaor/jaypay-rs/issues/461).

## Running it again

```
make images && make up
make load LOAD_ARGS="--scenario top_up --rates 5,10,20,40,80,160,320"
make load LOAD_ARGS="--scenario payment --rates 10,20,40,80,160"
make load LOAD_ARGS="--scenario remittance --rates 5,10,20,40,80,160,320"
```

`make up STACK=top-up` starts only what the top-ups use: the gateway, membership-service, banking-service, money-service and Prometheus, with Keycloak, PostgreSQL, Kafka, Vault and the collector they depend on, 13 containers in place of 28. The sites, the other services, Grafana and Alertmanager do not run, so `make smoke` and `make e2e` do not pass on it. Use it when only top-ups are measured, and say in the numbers which stack ran.

A run leaves its members and every request it made in the databases, 19,200 requests for one step at 320 a second. Start from empty volumes when the numbers are compared with these.
