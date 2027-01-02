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

After the last step it asks `GET /ledger/reconciliation?freshness=strict` of money-service. The run fails when the ledger and the wallets differ.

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

## Payments and remittances, measured on 2027-01-01

Measured on `main` at `d9a3de64` with 200 customers and 60 seconds a step, for [#449](https://github.com/chrysaor/jaypay-rs/issues/449). The machine was shared, with a load average of about 4 at the start. The memory is the highest `memory.peak` of the container since it started, and the four steps ran one after the other.

| Flow | Started a second | Completed a second | p50 | p95 | p99 | Refused | payment-service | remittance-service | money-service |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Payment | 80 | 80.0 | 0.006 s | 0.009 s | 0.012 s | 0 | 14.4 MiB | 7.2 MiB | 10.8 MiB |
| Payment | 160 | 159.97 | 0.007 s | 0.010 s | 0.014 s | 0 | 29.6 MiB | 7.2 MiB | 12.1 MiB |
| Remittance | 160 | 159.95 | 0.010 s | 0.019 s | 0.031 s | 0 | 30.4 MiB | 14.0 MiB | 19.7 MiB |
| Remittance | 320 | 319.72 | 0.062 s | 0.322 s | 2.292 s | 10 | 31.7 MiB | 26.4 MiB | 32.9 MiB |

No service started again and every request got an answer. What was different from 2026-12-09 is the limit of 64 requests at once: with the limit off, remittance-service and money-service started again at 320 remittances a second when the machine was busy.

The limit counts requests and not connections. Each connection copied every route of its service, 73 KiB in remittance-service and about 208 KiB in payment-service and money-service, until it closed. 320 idle connections and no request at all made payment-service reach 64 MiB and start again. A connection now shares the routes and takes about 18 KiB: 320 idle connections held 8.1 MiB.

The steps were not measured again with the change on a quiet machine, so nothing is said about its rate.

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

It then starts a port-forward to the listeners `web`, `admin` and `settlement` of the gateway, to Prometheus and to money-service, and stops them when the run ends. `--web`, `--admin`, `--settlement`, `--prometheus`, `--compose-file` and `--compose-project` are of the Compose stack and are not used. The staff accounts come from `--env-file` or the environment, as on Compose.

| What | Where it is read on the cluster | Where it is in the report |
| --- | --- | --- |
| The clock and the rows of PostgreSQL | `psql` in the pod `postgres-0` by `kubectl exec` | As on Compose |
| CPU and memory of a pod | `cpu.usageNanoCores` and `memory.workingSetBytes` of each pod in `stats/summary` of the kubelet of each node, every three seconds | `evidence.containers` of a step: `cpu` in percent of one core, `cores` and `memory` in percent against the limits of the pod, `memoryBytes` the highest working set. `samples.podSamples` counts the reads and the ones that failed |
| Restarts of a pod | `restartCount` and `lastState.terminated.reason` of its containers, before and after the step | `restarts`, and `oomKilled` when a container that started again was killed for its memory. Either names the pod in the text report |
| Connections of PostgreSQL by address | `pg_stat_activity` grouped by `client_addr`, every second | `samples.connections`: `open` and `busy`, the most connections at once and the most that were not idle, for all and in `byAddress` for each pod, or for its address when no pod of the namespace has it |
| Ledger after the run | `GET /ledger/reconciliation?freshness=strict` of money-service through the port-forward, as the gateway, with a token of its service account that lasts 10 minutes | As on Compose |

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

One scheduled reconciliation of 53 did not end. At 19:05:05 UTC, with about 206,000 entries, PostgreSQL answered `could not resize shared memory segment ... to 8388608 bytes: No space left on device`, three times in one statement. A parallel query takes its shared memory from `/dev/shm`, which is 64 MiB in the pod of PostgreSQL. The run was recorded as `FAILED` and `INCOMPLETE` with this failure, and the run of the next minute passed. After this measurement PostgreSQL got 256 MiB there, see [the retrospective](retrospectives/2026-12-27-a-parallel-query-found-no-room-in-dev-shm.md).

### Where the memory of PostgreSQL stops

The memory of the pod reached its limit of 1 GiB at about 50,000 entries, 9 minutes after the first top-up, and stayed there for the 40 minutes that followed. The kernel counted 202 times at the limit and killed no process. What the 1 GiB held, read from `memory.stat` of the cgroup every 15 seconds:

| Part | MiB at the limit | What it is |
| --- | --- | --- |
| Anonymous memory | 310 to 430 | The private memory of the backends, the same number as the sum of `Pss_Anon` of the processes. 70 backends of the services held 289 MiB, 4.1 MiB each. It follows the number of connections, which the pools limit, and not the size of the ledger |
| Shared memory | 150 to 175 | `shared_buffers` and the segments of parallel queries |
| Files | 540 to 640, with the shared memory in it | The page cache of the files of the databases. The kernel takes it back when the limit is reached |
| Kernel | 65 to 85 | Page tables, 31 to 40 MiB of it |

So the memory does not grow without an end. It stops at the limit, and the part that gives way is the page cache. That is what a larger ledger pays for: the databases held 2.9 GB at the end, 947 MB in wallet, 902 MB in money and 714 MB in event_flow, and about 400 MiB of page cache and 128 MB of `shared_buffers` held them. The kernel took 32.8 million pages back from the pod and read 19.0 million of them from the disk again. At 190,000 entries a backend waited on `IO:DataFileRead` in 3 of 20 samples, and at 320,000 one waited in every sample, each time in the insert into `outlast_inbox` of wallet-service. That table held 2,721,307 rows in 607 MB, seven for a top-up, with identifiers in no order. wallet-service deleted only the rows of the facts of the ledger, after 30 days, and never those of the steps. Since decision [0271](decisions/archive/0.23.0/0271-wallet-service-forgets-every-message-it-handled-after-14-days.md) it deletes both after 14 days.

The tool added to the anonymous memory. `make load --stack kubernetes` left two `psql` processes with an idle connection in the pod of PostgreSQL after every step, 30 after 15 steps, with 52 MiB of private memory. They ended with the cluster. PostgreSQL allows 200 connections, so about 70 steps on one cluster would have used them up. Ending the `kubectl` of the tool on this machine did not end the `psql` in the pod. After this measurement the tool names the session of each `psql` it starts, on the cluster and on Compose, and ends the backend of that name when the step ends, fails or is interrupted, and `psql` then leaves because its statement failed.

What grows with the ledger and is not changed is in [the limits](limitations.md#money-service): the reconciliation, which ran every minute until 0.24.0 and runs every 30 minutes since, and the rows of `outlast_inbox` of the last 14 days.

## Payout stops and recovery, measured on 2026-12-27

This measured the grant of a payout of one payment, which was deleted. The grant of a batch is in [Grants of payout batches](#grants-of-payout-batches-measured-on-2027-01-01).

For [#734](https://github.com/chrysaor/jaypay-rs/issues/734), a local test stopped payouts while the reply to a bank permission request was delayed. The ledger had granted permission for one KRW 5,000 reservation. A second instance retried the request after the stop. Every run kept one reservation and sent no second permission request.

This was a separate experiment on [91ddbd3c](https://github.com/chrysaor/jaypay-rs/commit/91ddbd3c) with temporary timing probes in the [payout tests](https://github.com/chrysaor/jaypay-rs/blob/91ddbd3c/backend/services/money-service/tests/payout_obligations/recovery_grant/dispatch.rs) and disposable PostgreSQL databases on Colima. The probe is outside the tree. `make load` does not reproduce these numbers.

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

### Unresolved payouts and pool contention

A second experiment on [bc1ef5ce](https://github.com/chrysaor/jaypay-rs/commit/bc1ef5ce) used a temporary probe in the [grant tests](https://github.com/chrysaor/jaypay-rs/blob/bc1ef5ce/backend/services/money-service/tests/payout_obligations/recovery_grant.rs). Each run used a fresh PostgreSQL container on a shared local Colima VM. For one merchant, prepare two equal batches and one spare attempt, each for KRW 10,000. Allow room for all of them in the test budgets. Grant each batch concurrently, finish the first before starting the second and leave both unresolved. Keep the spare ungranted.

After both batches, check out all ten connections in the ledger pool. Either return them before timing the HTTP stop or hold them for at least the first 25 ms of the request. The stop time includes the hold and ends at the response. It does not isolate pool wait time. Measure age from the earliest reservation timestamp to the database clock at inspection after the response.

Each row summarizes five runs. Times are in milliseconds. The last column is the greatest age observed in those five runs.

| Unresolved count | Unresolved KRW | Pool at stop | Median stop | Maximum stop | Oldest after stop |
| ---: | ---: | --- | ---: | ---: | ---: |
| 4 | 40,000 | Free | 13.201 | 14.686 | 128.846 |
| 4 | 40,000 | Held | 40.869 | 45.572 | 130.431 |
| 16 | 160,000 | Free | 11.928 | 20.339 | 276.227 |
| 16 | 160,000 | Held | 37.935 | 39.949 | 256.915 |
| 32 | 320,000 | Free | 11.562 | 15.619 | 514.222 |
| 32 | 320,000 | Held | 38.309 | 39.416 | 367.610 |

Retry every attempt with the pre-stop control, first through a fresh ledger pool and then through the original pool. Across the 30 runs, all 520 grants returned inquiry only on both retries. The spare was refused twice in every run. No reservation count or sum changed. The oldest reservation reached 838.472 ms after retries. The probe used Rust functions for grants and recovery and recorded no transfers, simulated bank receipts or ledger confirmations.

### Recovery checks and limits

Three existing tests passed five times each on the same revision. The [lost reply test](https://github.com/chrysaor/jaypay-rs/blob/bc1ef5ce/backend/services/money-service/tests/payout_obligations/recovery_grant/dispatch.rs) kept one reservation after a restart of the client and a stop. After the control incarnation changed, the [expired verification](../backend/services/money-service/tests/payout_obligations/verification.rs) could not resume and a [clean reconciliation](../backend/services/money-service/tests/reconciliation_runs.rs) could not lift a block even at the same revision.

These trials establish no operating limit. The batches finished before the stop. Sustained load, grants racing the stop, crashes around the other commits and reconciliation against bank evidence after restoring a snapshot from before the grant remain open. Changing the control incarnation in a test does not restore that snapshot.

## Both judgements of the bank on 45 made days, played on 2026-12-27

For [#961](https://github.com/chrysaor/jaypay-rs/issues/961), the [seeded tests](testing.md#money-service) played the daily comparison of the balances and the matching of each line on the same ledger and the same statements, for seeds 1 to 20 over 45 days each, followed by two quiet days. The bank is the mock of the tests and each seed has a disposable PostgreSQL on Colima. `make load` does not reproduce these numbers. The line under [Running it again](#running-it-again) does.

Days of top-ups, transfers between members and payouts that settle, without a fault:

| Seeds | Results of the matching | `SAME` | `STRICTER` | `MISSED` | `NOT_COMPARABLE` | Open items at the end | Seconds |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 20 | 1,144 | 895 | 0 | 249 | 0 | 0 | 235 |

Every seed ended `BALANCED` on every day. Each of the 249 `MISSED` results is on a day with a line that the bank listed a day after its entry. The sums called that day `DIFFERENCE_FOUND`, and a later result of the matching, which had the line by then, took it as one of timing. No `MISSED` was on any other day.

One fault on the middle day, 20 seeds for each fault:

| Fault | The sums | The matching |
| --- | --- | --- |
| An entry without its line | `DIFFERENCE_FOUND` 20 of 20 | `DIFFERENCE` 20 of 20 |
| A line without its entry | `DIFFERENCE_FOUND` 20 of 20 | `DIFFERENCE` 20 of 20 |
| A line of another amount | `DIFFERENCE_FOUND` 20 of 20 | `DIFFERENCE` 20 of 20 |
| A top-up listed twice | `DIFFERENCE_FOUND` 20 of 20 | `DIFFERENCE` 20 of 20 |
| A payout paid twice | `DIFFERENCE_FOUND` 20 of 20 | `DIFFERENCE` 20 of 20 |
| Two payouts with each other's amounts | `AGREES` 20 of 20 | `DIFFERENCE` 20 of 20 |
| A line that names another request | `AGREES` 20 of 20 | `DIFFERENCE` 20 of 20 |
| Two lines apart by as much as each other | `AGREES` 20 of 20 | `DIFFERENCE` 20 of 20 |
| A payout under another number than its receipt | `AGREES` 20 of 20 | `DIFFERENCE` 20 of 20 |
| A statement that does not follow the day before | `AGREES` 20 of 20 | No result from that day on, 20 of 20 |

The matching called no day with a fault `BALANCED`. The day with a fault has no line listed a day later and no entry at the end of the day of the bank, so that the sums judge the fault alone.

Days on which a payout was sent back or held:

| Seeds | Seeds that stayed a `DIFFERENCE` to the end | Open items at the end | `STRICTER` | `MISSED` | Seconds |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 20 | 20 | 1,196 | 676 | 8 | 242 |

No item of a payout that was sent back or held closed, in any seed. A payout held leaves two items. A payout sent back on its own day leaves four, and one sent back a day after it was matched leaves the line and the entry of its return. The 8 `MISSED` results are on days before the first such payout, each with a line listed a day later.

The four tests ran together in 24 minutes 59 seconds with four test threads, and one seed took 10 to 15 seconds. The run of the payouts sent back or held is a second run, after its expectation of a return on a later day was corrected.

## Payouts under load, stops, lost receipts and ended processes, measured on 2026-12-27

The grants, the stops, the receipts and the ended processes here are those of a payout of one payment, which was deleted. Those of a batch are in [Grants of payout batches](#grants-of-payout-batches-measured-on-2027-01-01).

For [#735](https://github.com/chrysaor/jaypay-rs/issues/735), six tests measured what the ledger does with payouts before the stop of one merchant is switched on: grants at a steady rate, stops while grants are asked, receipts that never come, a ledger process that ends around a commit, the reconciliation of a large ledger and the look that judges the days read again. The limits each number was compared with were written down before the run and were not changed after it.

The product is `main` at [a03c3fea](https://github.com/chrysaor/jaypay-rs/commit/a03c3fea). The tests are those under [Running it again](#running-it-again), built without optimisation as every test is, with at most four build jobs and one test thread. Each test had a disposable PostgreSQL 18.7 on Colima, on a shared machine of 14 cores and 36 GiB that ran nothing else of this repository. Its load average of one minute was 4.27 at the start, between 2.6 and 5.5 while the tests ran and 3.94 at the end. The whole run took 61 minutes. `make load` does not reproduce these numbers.

The ledger ran as two instances on one PostgreSQL, each asked through the client of banking-service, with payouts of KRW 10,000 of 50 merchants. No bank was called: a receipt was sent to the ledger as banking-service would send it. Times are milliseconds unless a column says otherwise. The p99 is the value at rank 0.99 times the sample count rounded up in ascending order.

### Grants at a steady rate

Two minutes at each rate, every grant confirmed by its receipt.

| Asked a second | Asked | Granted | Refused or inquire | p50 | p95 | p99 | Maximum | Slower than 2 s |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 5 | 600 | 600 | 0 | 14.799 | 16.106 | 17.944 | 40.360 | 0 |
| 10 | 1,200 | 1,200 | 0 | 16.666 | 18.367 | 19.037 | 45.568 | 0 |
| 20 | 2,400 | 2,400 | 0 | 16.571 | 18.586 | 21.396 | 56.840 | 0 |
| 40 | 4,800 | 4,800 | 0 | 16.252 | 18.690 | 20.807 | 84.743 | 0 |

The limit was a p99 of 250 ms at 10 a second, no grant slower than 2 seconds and no payout reserved twice. All three held, and the 9,000 payouts left 9,000 reservations, one for each attempt. The p99 did not rise up to 40 a second, so the rate at which it does was not found.

### Stops while grants are asked

Grants were asked at 10 a second for 309 seconds. Every 7 seconds a stop was set and lifted 500 ms later, 20 of one merchant and 20 of everyone in turn. During each stop one more grant was asked inside its scope, and one after its lift.

| Measurement | Value |
| --- | ---: |
| Stops, of one merchant and of everyone | 40 |
| Grants asked beside the stops | 3,090 |
| Of these granted | 2,977 |
| Of these refused | 113 |
| Grants asked in the scope of a stop while it held | 140 |
| Of these granted | 0 |
| Reservations whose revision lies inside a stop of their merchant or of everyone | 0 |
| Asked during a stop for that purpose, refused | 40 of 40 |
| Asked after the lift for that purpose, granted | 40 of 40 |
| p99 of a grant beside the stops | 19.955 |
| Stop request, p50 | 8.518 |
| Stop request, p99 and maximum | 13.804 |
| Stop requests over 5 s | 0 |

The limit was no grant in the scope of a stop after its commit, a p99 of the stop request of 1 second and none over 5 seconds. All three held. The 140 asked in the scope of a stop are 100 of the steady load and the 40 asked for that purpose. The other 13 of the 113 refusals were asked outside a stop and were not looked at one by one: a grant that carries the revision from before a stop or a lift is refused, and the test does not ask it again.

Two earlier runs of this test do not count. Its identity for the ledger lasted 300 seconds and the run takes 327. In the first, a grant asked during a stop after that time was answered inquire only where the test expected a refusal, and the test stopped. In the second, the 96 grants asked after 299.6 seconds were answered inquire only and none of them left a reservation: 2,926 were granted and 2,926 reserved, with 0 reservations inside a stop. The identity of the test now lasts an hour. An identity that ended gives no grant.

The count goes by the revision a reservation carries, so it cannot see a grant asked before a stop and committed after it under the older revision. The lock of the control rules that out and not this measurement: a grant holds the control shared until its commit and compares the revision under that lock, and a stop takes it alone. A grant that came first ends before the stop commits, and one that waited finds the new revision and is refused.

### Receipts that never come

Five minutes at 10 a second with the receipt of every 100th payout left out, and again with every 20th. The unresolved payouts were counted at the end and once more a minute later.

| Receipts lost | Granted | Lost | Unresolved at the end | Unresolved KRW | A minute later | Oldest then, seconds | p99 of a grant |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 in 100 | 3,000 | 30 | 30 | 300,000 | 30 | 359.978 | 19.834 |
| 1 in 20 | 3,000 | 150 | 150 | 1,500,000 | 150 | 359.874 | 19.872 |

The limit was a count within one of the share lost times the count, that does not shrink by itself, and a refusal of the next grant once the count is the limit of unresolved payouts. All held: with the limit set to the count, the next grant was refused in both runs. Nothing but a receipt or a person resolves such a payout, so the count grows with the time it takes someone to look.

### A ledger process ended around a commit

The ledger ran as a process of its own and was killed while a trigger held it before or inside a commit, or after the commit with its answer held back, twice at each boundary. The counts were read after the database session of the dead process was gone, and again after the caller sent the same request once more.

| Commit | Ended | Rows after the end | After the request was sent again | Runs |
| --- | --- | ---: | ---: | ---: |
| Record of a payout | Before the commit | 0 | 1 | 2 |
| Record of a payout | Inside the commit | 1 | 1 | 2 |
| Record of a payout | After the commit | 1 | 1 | 2 |
| Receipt of a payout | Before the commit | 0 | 1 | 2 |
| Receipt of a payout | Inside the commit | 1 | 1 | 2 |
| Receipt of a payout | After the commit | 1 | 1 | 2 |
| Lift of a block by reconciliation | Before the commit | 0 | 1 | 2 |
| Lift of a block by reconciliation | Inside the commit | 1 | 1 | 2 |
| Lift of a block by reconciliation | After the commit | 1 | 1 | 2 |

The limit was a count of 0 or 1 for every row the commit writes and at most one attempt at the bank. It held in all 18 ends, and each of the six payouts whose receipt was ended had one bank attempt. A commit that the process was killed inside was found committed in all six cases, which is what this probe saw and not a rule: read the ledger after a crash.

A lift ended before its commit is not free at once. Its key answered `PAYOUT_LIFT_NOT_ENDED` for 60.019 and 60.018 seconds, 526 and 532 times at the pace of the test, then let go, and a lift under a new key closed the block. A lift ended inside or after its commit answered the same key in 3 ms. The reservation of a grant ended around its commit is in [Interruptions and restore](#interruptions-and-restore).

### Reconciliation of a large ledger

A ledger of entries of two lines each, made by SQL for 1,000 merchants, was reconciled through the endpoint that an operator asks, with its budget of 8 seconds.

| Entries | Merchants that differ | Scope | Result | Run, seconds | Answered in, seconds |
| ---: | ---: | --- | --- | ---: | ---: |
| 100,000 | 0 | `CLEAN` | `PASS` | 0.154 | 0.165 |
| 100,000 | 1 | `MERCHANT_ONLY` | `MISMATCH` | 0.132 | 0.141 |
| 100,000 | 100 | `MERCHANT_ONLY` | `MISMATCH` | 0.133 | 0.141 |
| 100,000 | 101 | `GLOBAL` | `MISMATCH` | 0.132 | 0.138 |
| 1,000,000 | 0 | `CLEAN` | `PASS` | 1.238 | 1.248 |
| 1,000,000 | 1 | `MERCHANT_ONLY` | `MISMATCH` | 0.974 | 0.984 |
| 1,000,000 | 100 | `MERCHANT_ONLY` | `MISMATCH` | 1.057 | 1.067 |
| 1,000,000 | 101 | `GLOBAL` | `MISMATCH` | 0.974 | 1.030 |

The limit was a run of 10 seconds at a million entries and these four scopes. Both held. The run grew tenfold with the entries, so the 8 seconds of a read asked for would be reached near seven million entries of this shape on this machine, which was not run.

### The look that judges the days read again

40 days were played from a seed. Then matches that close two items each were added by SQL behind the walk of the entries, spread over the days, every tenth across two days, and the pass looked until it judged. The longest statement was sampled from `pg_stat_activity` every 10 ms.

| Items added | Looks that judged nothing first | The look that judged, seconds | Its longest statement, seconds | Days judged again |
| ---: | ---: | ---: | ---: | ---: |
| 500,000 | 0 | 2.458 | 2.192 | 37 |
| 1,000,000 | 1 | 4.993 | 4.850 | 37 |
| 1,000,000 | 1 | 4.953 | 4.813 | 37 |
| 2,000,000 | 2 | 9.784 | 9.553 | 37 |
| 4,000,000 | 4 | None in eight looks | 10.114, ended by the limit | 0 |

The limit was 5 seconds at the size to promise, half of the 10 seconds after which `DATABASE_STATEMENT_MS` ends a statement. A million items passed it with 0.15 seconds to spare and two million did not. The statement grew with the items, about 4.8 seconds for each million. At four million the statement was ended at 10 seconds in each of the four looks that tried, every one of them ended `Incomplete` with `StoreFailed`, and no day was judged again. Nothing in the pass makes the next look smaller, so at that size the days read stay as they were judged before until someone acts. Between two and four million the size at which this begins was not looked for, and 4.8 seconds a million puts it near 2.1 million on this machine.

Each look before the one that judged took 0.5 to 0.7 seconds and judged no day, one such look for every 500,000 entries added. Why was not looked for. The first run of this test asked for one look and so measured nothing at a million items and more, and its fill was ended by the lock timeout of the owner at two million. The test now looks up to eight times and fills without that timeout.

Since [#961](https://github.com/chrysaor/jaypay-rs/issues/961) the judgement reads the open items, the matches and the pairs in parts of 5,000 inside its one transaction, decision [0270](decisions/archive/0.23.0/0270-the-days-read-are-judged-from-parts-of-5000-inside-one-transaction.md). Both forms were measured once at each size on 2026-12-27, one run after another on the same machine, which other work shared. The one statement gave the numbers of the table above again.

| Items added | One statement: the look that judged, seconds | Its longest statement, seconds | In parts: the look that judged, seconds | Its longest statement, seconds | Days judged again, in parts |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 1,000,000 | 4.972 | 4.830 | 5.759 | 0.208 | 37 |
| 2,000,000 | 9.811 | 9.581 | 12.859 | 0.136 | 37 |
| 4,000,000 | None in eight looks | 10.130, ended by the limit | 30.521 | 0.115 | 37 |

In parts no statement came near the limit of 5 seconds, and its time did not grow with the items. The look as a whole is slower than the one statement was where that one ended, by 0.8 seconds at a million items and by 3.0 at two million, and it grows a little faster than the items: 5.8, 6.4 and 7.6 seconds for each million. A statement of the matches orders the keys of one day before it takes 5,000 of them, and a day held about 13,500, 27,000 and 54,000 matches at the three sizes. The judgement has the 180 seconds of the lease. Nothing above four million items and no day larger than 54,000 matches was measured, so the size at which that limit is reached is not known. The looks before the one that judged were as before, one for every 500,000 entries added.

### What the numbers say about limits

None of these is a limit of real money. They are values of this machine and of a ledger that calls no bank, and the limits of [#735](https://github.com/chrysaor/jaypay-rs/issues/735) are not decided. As a proposal, with the rate, the share lost, the time until a person looks and the cap of one payout as the inputs someone has to choose:

| Limit | How it follows | With 10 a second, 1 in 100 lost, an hour to look and KRW 10,000 a payout |
| --- | --- | ---: |
| Payouts of everyone in one round | 60 seconds × the rate × 2 | 1,200 |
| Payouts of one merchant in one round | 60 seconds × the rate of that merchant × 2 | 24 for one of 50 equal merchants |
| Unresolved payouts | The share lost × the rate × the time until a person looks | 360 |
| Amount of each | The count × the cap of one payout | KRW 12,000,000, 240,000 and 3,600,000 |

The measured side of this is that 40 a second, four times the rate of the example, kept the p99 of a grant at 21 ms, and that 300 seconds with 1 in 100 and 1 in 20 lost left 30 and 150 unresolved, which is the share times the rate times the time. With 1 in 20 lost the hour gives 1,800. The limit of one merchant in one round is the most that can leave for a merchant whose books differ before a stop holds.

### What was not measured

- A bank. No transfer was sent, so the time of a payout from its grant to its receipt is not in these numbers.
- The rate at which grants slow down. 40 a second was the highest asked.
- More than two instances of the ledger.
- The reconciliation after a restore to a point in time against the evidence of the bank, a run across a real midnight, and AWS.
- How long the record and the grant of a payout wait while the blocks of 100 merchants are opened in one transaction. That code does not exist yet.
- Open lines in the look that judges again. Every item added was closed by a match.
- A build with optimisation. The services ran as the tests build them.

## Grants of payout batches, measured on 2027-01-01

For [#734](https://github.com/chrysaor/jaypay-rs/issues/734), measured again after a merchant is paid by batch and in no other way, decision [0325](decisions/archive/0.23.0/0325-a-merchant-is-paid-by-batch-and-in-no-other-way.md). The two sections of 2026-12-27 above measured the grant of a payout of one payment, which no longer exists.

### What each number is compared with

These were written and committed before the long runs and were not changed after them.

| Measurement | Compared with |
| --- | --- |
| Grants at 10 batches a second | The p99 of the grant at the ledger is at most 250 ms, no grant takes longer than 2 seconds and every request is accepted |
| 500 batches asked together, 32 in flight | All are asked within 60 seconds, no grant takes longer than 2 seconds and nothing is unresolved 120 seconds after the first was asked |
| Every batch, in every test | One reservation, a charge of the round and of the unresolved amount equal to the reservations, and one transfer at the bank |
| A stop of everyone while grants are asked | No reservation is committed between the commit of the stop and the commit of its lift, by the commit times of PostgreSQL and by the revisions. The p99 of the request of a stop is at most 1 second and none takes longer than 5 |
| A reconciliation that decides a round | A ledger of one million entries is reconciled inside the budget of 25 seconds. A batch refused while it runs leaves once when it is asked again. How long it waits has no limit of its own and is compared with the time of the reconciliation |
| Batches the bank did not answer for | After every other batch was told, the unresolved amount is the sum of exactly these batches, and it is the same 30 seconds later. At the limit the next batch is refused. The evidence of one batch frees its amount once, and asking again frees nothing more |
| A ledger process ended around the commit of a grant | Before the commit nothing is reserved or charged, after it one reservation and one charge, inside it one of the two. The bank has no transfer until the batch is sent again, and then one |
| A ledger restored into a new database | After its incarnation is replaced no batch is granted, with the control read before the restore and with the new one. The times have nothing to be compared with |

### How it was measured

The product is `main` at [cf9aed4c](https://github.com/chrysaor/jaypay-rs/commit/cf9aed4c). The tests are those of `grant_measured` under [Running it again](#running-it-again), built without optimisation as every test is, with one test thread and one test at a time. Each test had a disposable PostgreSQL 18.7 on Colima, on a shared machine of 14 cores and 36 GiB on which other sessions kept about twenty idle PostgreSQL containers. Its load average of one minute was between 3.0 and 3.9 at the start and at the end of every run. The runs took 12 minutes together. After them the tests were changed only so that a test that fails ends: no task it starts owns the container of its PostgreSQL. `make load` does not reproduce these numbers.

A batch is asked as payment-service asks it: `POST /banking/payout-batches/prepare` of banking-service, which keeps the attempt, asks the ledger for the grant and books the transfer at the simulated bank. Two instances of banking-service each ask an instance of the ledger of their own, and the four share one PostgreSQL with the databases of both services. Each batch is the batch of a day of a merchant of its own, two payments and KRW 20,000 unless a table says otherwise, recorded and made over the routes of the ledger. Where evidence is told, two delivery workers of banking-service tell the ledger as the product does. The three limits of the ledger were KRW 10,000,000,000, so no limit refused a batch except where the test lowered one. Times are milliseconds unless a column says otherwise. The p99 is the value at rank 0.99 times the sample count rounded up in ascending order. "At the ledger" is the time of `POST /ledger/payout-batches/dispatch-grants` seen in the process of the ledger, and "prepare" the whole request as its caller saw it.

### Grants at a steady rate and all together

30 seconds at each rate, with the control read once before, then 500 batches asked together with 32 requests in flight. The delivery workers ran beside them.

| Asked | Batches | Accepted | At the ledger p50 | p95 | p99 | Maximum | Prepare p50 | p95 | p99 | Maximum | Slower than 2 s | Most batches unresolved at once |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 5 a second | 150 | 150 | 14.847 | 17.951 | 32.011 | 34.135 | 33.684 | 39.525 | 51.286 | 64.844 | 0 | 5 |
| 10 a second | 300 | 300 | 12.356 | 14.374 | 15.164 | 16.565 | 27.986 | 31.576 | 33.111 | 41.317 | 0 | 10 |
| 20 a second | 600 | 600 | 9.029 | 10.815 | 11.799 | 13.284 | 21.450 | 25.500 | 27.118 | 33.296 | 0 | 20 |
| 500 together | 500 | 500 | 82.080 | 164.933 | 192.399 | 213.965 | 102.102 | 193.910 | 237.883 | 273.890 | 0 | 487 |

Every limit held. The 500 were all asked after 1.729 seconds, 289 a second, and nothing was unresolved 6.368 seconds after the first. The 1,550 batches left 1,550 reservations and 1,550 transfers of KRW 31,000,000, which is also what the round was charged with. The rate at which a grant slows down was not found: it was faster at 20 a second than at 5, and why was not looked for.

The unresolved amount is charged at the grant and freed when the ledger has the evidence, so it counts every batch that is on its way and not only those that went wrong. At a steady rate that was one second of batches, because a delivery worker looks for work each second. Asked together, 487 of the 500 batches, KRW 9,740,000, were unresolved at once: the grants were faster than the evidence, which reached the ledger at about 100 batches a second.

The grant reads the payments of its batch. Ten batches of each size, asked one after another:

| Payments in the batch | At the ledger p50 | Maximum | Prepare p50 | Maximum |
| ---: | ---: | ---: | ---: | ---: |
| 1 | 8.267 | 23.318 | 19.339 | 49.254 |
| 100 | 8.588 | 23.181 | 20.010 | 49.438 |
| 1,000 | 13.025 | 27.816 | 24.998 | 54.910 |
| 10,000 | 59.752 | 76.014 | 74.005 | 108.108 |

The maximum of the first three is the first request of its run.

### A stop of everyone while grants are asked

Batches were asked at 20 a second for 111 seconds, each with the control read just before. 100 times a stop of everyone was set over `POST /ledger/payout-blocks` and lifted 400 ms later, with 600 ms to the next. Before that, 100 stops were set and lifted with no grant beside them. PostgreSQL kept the time of every commit, `track_commit_timestamp`.

| Measurement | Samples | p50 | p99 | Maximum |
| --- | ---: | ---: | ---: | ---: |
| Request of a stop, nothing beside it | 100 | 4.419 | 8.479 | 9.164 |
| Its transaction, from its start to its commit | 100 | 3.555 | 7.430 | 7.829 |
| Request of a stop, beside grants | 100 | 7.283 | 13.028 | 13.386 |
| Its transaction, from its start to its commit | 100 | 5.931 | 11.588 | 11.732 |
| A stop or a lift seen waiting for the control | 17 | 2.978 | 6.183 | 6.183 |
| A grant seen waiting for the control | 13 | 2.051 | 4.192 | 4.192 |
| Grant at the ledger, all 2,220 | 2,220 | 7.570 | 9.868 | 23.927 |

| Count | Value |
| --- | ---: |
| Batches asked, and accepted at once | 2,220 and 1,373 |
| Refused, and accepted when asked again after the last lift | 847 and 847 |
| Requests that began after the answer of a stop and ended before its lift was asked, and accepted | 776 and 0 |
| Reservations committed between the commit of a stop and the commit of its lift | 0 |
| Reservations whose revision lies under a stop | 0 |
| Batches granted before the commit of a stop and booked at the bank after it, and their amount | 14 and KRW 280,000 |
| Stops that took longer than 5 seconds | 0 |

Every limit held. The waits are what a look at `pg_stat_activity` each millisecond saw, so a wait shorter than that is mostly not in them, and their count is not the count of the waits. The commit of a stop was not timed alone: the product has no probe there, and the row above is the transaction from its first statement to the time PostgreSQL gives its commit. The 14 batches are what a stop does not take back: they had their grant when it committed, 0.14 for each stop at 20 a second. The test that counts the reservations between the commits was given two such rows by SQL and saw both, and the count by revision saw one.

### A reconciliation that decides a round

The ledger had one million entries of two lines each for 1,000 merchants, made by SQL. Batches were asked at 10 a second for 72 seconds, and a batch that was refused was asked again every 50 ms with the control read anew. Every 12 seconds both instances ran the step of the schedule at once, with the timing of the product except for the 60 seconds between two slots.

| Measurement | Value |
| --- | ---: |
| Rounds decided, and slots in which both instances decided | 5 and 0 |
| Reconciliation, p50 and maximum | 1,101 and 1,305 |
| From the claim of the slot to the round, p50 and maximum | 1,120 and 1,354 |
| Batches asked, and refused at first | 720 and 60 |
| Refusals of the ledger in all, and the most for one batch | 536 and 17 |
| From the first request of a refused batch until it left, p50, p99 and maximum | 646, 1,354 and 1,354 |
| Grant at the ledger, p99 and maximum, refusals among them | 29.852 and 82.743 |
| Batches that left once | 720 |

Measured on 0.23.0, whose reconciliation held the payouts while it read. Since 0.24.0 nothing is refused for a reading, decision [0339](decisions/0339-a-round-opens-at-the-end-of-a-clean-reading-less-what-the-reading-saw-and-nothing-holds-the-payouts-while-it-reads.md), and the test now counts the rounds that were opened and that every batch left once. The numbers above were not measured again.

The limit held: 1.3 seconds of the 25. A batch waits as long as the reconciliation runs, and no longer. The 60 are the batches of 10 a second that were asked in the 1.1 seconds of five reconciliations. Here the test asked again after 50 ms. In the product a refused batch is asked again by the next run of `pay-merchants-by-batch`, so a batch that meets the reconciliation of its minute leaves a run later, and how long that is was not measured.

### Batches the bank did not answer for

600 batches at 10 a second for 60 seconds. Every twentieth was for an account that the simulated bank leaves without an answer, 30 batches and KRW 600,000.

| Moment | Unresolved batches | Unresolved amount, KRW | Age of the oldest, seconds |
| --- | ---: | ---: | ---: |
| After 10 seconds | 6 to 11 | 120,000 to 220,000 | 10.0 |
| After 30 seconds | 20 to 25 | 400,000 to 500,000 | 30.1 |
| The most, after 59 seconds | 39 | 780,000 | 59.3 |
| At the last grant | 35 | 700,000 | 59.9 |
| 0.6 seconds later, every other batch told | 30 | 600,000 | 60.5 |
| 30 seconds later | 30 | 600,000 | 90.6 |
| After the evidence of one batch | 29 | 580,000 | 91.0 |

Every limit held. The amount grew by KRW 10,000 a second, the rate times the share times the amount of a batch, above the 5 to 10 batches on their way, and it did not fall by itself. The 570 batches the bank answered for were ended at the ledger 0.537 seconds after their grant at p50, 1.010 at p99 and 1.016 at the most. With the limit of the unresolved amount at KRW 600,000 the next batch was refused. One transfer was then marked as moved at the bank and asked about: its KRW 20,000 were free 0.279 seconds after the inquiry, two more inquiries and two more requests to prepare freed nothing, and the batch that had been refused was granted.

### A ledger process ended around the commit of a grant

The ledger ran as a process of its own, was paused by a trigger on `payout_batch_reservation` before or inside the commit of the grant, or had its answer held back after it, and was killed there. Three times each:

| Ended | Reservations | Charges of the round and of the unresolved amount | Transfers at the bank | Answer of banking-service | After it was sent again by three instances |
| --- | ---: | ---: | ---: | --- | --- |
| Before the commit | 0, 0, 0 | 0, 0, 0 | 0, 0, 0 | 202 | One reservation, one charge, one transfer |
| Inside the commit | 1, 1, 1 | 1, 1, 1 | 0, 0, 0 | 202 | One reservation, one charge, one transfer |
| After the commit, before the answer | 1, 1, 1 | 1, 1, 1 | 0, 0, 0 | 202 | One reservation, one charge, one transfer |

The limit held in all nine. PostgreSQL finished each of the three commits that the process was killed in. banking-service answers 202 for a grant whose answer it lost and sends nothing, so the batch waits for the next request.

### A ledger restored into a new database

A ledger of one million entries with one granted batch, 458 MB, was dumped and loaded into a new database of the same PostgreSQL with `pg_dump` and `psql`, three times, and a ledger was started on the copy.

| Measurement | First | Second | Third |
| --- | ---: | ---: | ---: |
| Dump, create and load, seconds | 11.654 | 11.581 | 12.222 |
| Until a ledger served on the copy, seconds | 11.669 | 11.596 | 12.237 |
| Before the incarnation was replaced: the granted batch asked again | Granted | Granted | Granted |
| Before the incarnation was replaced: a batch made before the dump | Granted, a new reservation | Granted, a new reservation | Granted, a new reservation |
| Replacing the incarnation, [step 1 of the runbook](runbooks/payout-control-incarnation.md#1-replace-the-incarnation-in-money-service) | 1.349 | 1.414 | 1.387 |
| After it: three batches, each with the old control and the new | 6 of 6 refused | 6 of 6 refused | 6 of 6 refused |
| Each refusal | 9.139 | 8.571 | 7.884 |
| Reservations and charges after the refusals | Unchanged | Unchanged | Unchanged |

The limit held. What the second and third rows show has no limit and is what the runbook says: a restored ledger has the control of its backup, and it grants as before until a person replaces the incarnation. Nothing refuses in the time between the start of money-service on a restored database and that statement.

### How the three limits follow

On 2027-01-01 the owner approved the delays above and how each limit follows, and no amount. The amounts in the table are a worked example, not what other payment companies use. Every limit stays at zero until the owner approves an amount for an environment from the volume expected there. The largest batch of a merchant is set for each merchant from the sales its admission expects, and looked at again once it has a history of payouts.

The ledger has [three limits](runbooks/payout-budget-limits.md): the amount of all batches in one round, the unresolved amount, and the largest batch of a merchant. With the inputs someone has to choose:

| Limit | What was measured | How it follows | With 500 merchants, KRW 1,000,000 a batch at most, 1 in 100 not answered and a person who looks the same day |
| --- | --- | --- | ---: |
| Amount of all batches in one round | A round opens at the end of each clean reading, which a payout run asks for before money moves, and 500 batches asked together are granted in 2 seconds | The batches of one morning, divided by the payout runs the morning may take, one every 5 minutes. Below the sum of a morning, the rest is refused until the next round and leaves a run later | KRW 500,000,000 for one run, 100,000,000 for five |
| Unresolved amount | Every batch is unresolved from its grant to its evidence, 0.5 to 1.0 seconds, and 487 of 500 asked together were unresolved at once. Unanswered batches stay until a person acts | The batches on their way at once, plus the share not answered × the batches × the amount, for as many days as nobody looks | KRW 500,000,000 for the morning, of which 5,000,000 stay |
| Largest batch of a merchant | The grant of 10,000 payments took 60 ms. No amount changes its time | The most a merchant whose books are wrong can be sent before a stop holds, since a stop does not take back a grant | KRW 1,000,000 |

An unresolved limit below the sum of a morning does not lose a batch. It refuses the later ones until the evidence of the earlier ones arrives, 6 seconds for 500 here, and they leave with the next run of payment-service.

### What these runs did not measure

- A bank. The simulated bank books in the transaction of banking-service and answers at once, so the time from a grant to its evidence is that of the delivery worker alone.
- payment-service. Its run `pay-merchants-by-batch` decides when a refused batch is asked again, and the tests asked in its place.
- The commit of a stop alone, see above, and the stop of one merchant.
- The rate at which grants slow down. 20 a second for 30 seconds and 289 a second for 2 seconds were the most.
- Rounds 60 seconds apart, a ledger of more than a million entries, and more than 500 batches together.
- A restore from a base backup or to a point in time, a restore of the database of banking-service, and the steps of the runbook after the first.
- More than two instances of each service, a build with optimisation, and AWS.

## The reading of a large ledger, statement by statement, measured on 2027-01-02

For [#1262](https://github.com/chrysaor/jaypay-rs/issues/1262), after which a payout asks for the reading of the ledger that it needs, decision [0339](decisions/0339-a-round-opens-at-the-end-of-a-clean-reading-less-what-the-reading-saw-and-nothing-holds-the-payouts-while-it-reads.md). The time limit of that reading then decides whether a merchant is paid, so it was measured on ledgers larger than the million entries of [2026-12-27](#reconciliation-of-a-large-ledger). No constant was changed by these runs.

### How it was measured

The test is `the_statements_of_a_reading` under [Running it again](#running-it-again), on the branch of #1262, whose product code is that of commit `eb68a7de`, built with optimisation. It had a disposable PostgreSQL 18.7 with `pg_stat_statements` and the settings of the image, 128 MB of shared buffers and 4 MB of working memory, on Colima with 6 cores and 15.6 GiB, on a shared machine of 14 cores.

The ledger is made by SQL in groups of four entries of two lines each: a top-up that is claimed, its settlement at the bank, and two payments from a wallet to a merchant. Each top-up has a clearing account of its own that nets to zero, as in the product. `wallet` and `account_balance` are filled from the lines, so every reading is `PASS` and `CLEAN`, and the test fails on any other. A reading is asked over `GET /ledger/reconciliation`, one after another. Its time is that of the kept run, and the time of each statement is what `pg_stat_statements` counted for it after a reset before the reading, each called once. Then the readings are repeated beside 50 payments a second, each one entry, two lines, one row of `wallet` and one of `account_balance` in a transaction of its own.

The first runs of one and five million entries had a load average of one minute between 7.6 and 8.8 from other sessions, the later runs between 3.9 and 5.9. Both are given, because the difference is as large as the one between the sizes. 20 million entries were not run: the disk of the Colima machine had 17 GiB free and the ledger of ten million took 4.7 GiB before the sorts of the reading. The ledger of ten million was read 12 times for each row, and so was that of five million in its second run, so their p99 is their longest reading.

### The reading

| Entries | Lines | Wallets | Merchants | Ledger, MiB | Beside payments | Load average | Readings | p50, seconds | p99, seconds | Longest, seconds |
| ---: | ---: | ---: | ---: | ---: | --- | ---: | ---: | ---: | ---: | ---: |
| 1,000,000 | 2,000,002 | 100,000 | 1,000 | 470 | no | 3.9 | 30 | 1.851 | 1.950 | 1.950 |
| 1,000,000 | 2,000,002 | 100,000 | 1,000 | 470 | 50 a second | 3.9 to 4.1 | 30 | 1.860 | 1.884 | 1.884 |
| 1,000,000 | 2,000,002 | 100,000 | 1,000 | 470 | no | 7.6 to 8.8 | 30 | 2.750 | 3.127 | 3.127 |
| 1,000,000 | 2,000,002 | 100,000 | 1,000 | 470 | 50 a second | 7.6 to 8.8 | 30 | 3.128 | 4.294 | 4.294 |
| 5,000,000 | 10,000,002 | 1,000,000 | 10,000 | 2,396 | no | 4.2 | 12 | 11.920 | 12.112 | 12.112 |
| 5,000,000 | 10,000,002 | 1,000,000 | 10,000 | 2,396 | 50 a second | 4.2 | 12 | 12.241 | 12.419 | 12.419 |
| 5,000,000 | 10,000,002 | 1,000,000 | 10,000 | 2,396 | no | 8.1 to 8.7 | 30 | 16.260 | 46.818 | 46.818 |
| 5,000,000 | 10,000,002 | 1,000,000 | 10,000 | 2,396 | 50 a second | 8.1 to 8.7 | 30 | 15.764 | 19.415 | 19.415 |
| 10,000,000 | 20,000,002 | 1,000,000 | 10,000 | 4,708 | no | 5.9 falling to 4.0 | 12 | 25.451 | 27.398 | 27.398 |
| 10,000,000 | 20,000,002 | 1,000,000 | 10,000 | 4,708 | 50 a second | 5.9 falling to 4.0 | 12 | 20.413 | 20.537 | 20.537 |

The time the caller waited was within 0.1 seconds of the run in every row. 50 payments a second beside the reading changed nothing that the load of the machine did not change more: at ten million the readings beside payments were the faster ones, run later on a quieter machine. The 46.8 seconds at five million were one reading among the first after the ledger was made, on the loaded machine, and the next longest of that row was below 20 seconds. It is kept as measured and is why a limit is not set from one run.

A reading took 1.9 seconds for each million entries at one million and 2.0 to 2.5 at five and ten million, on the quieter machine. The run of 2026-12-27 took 1.2 seconds for a million entries of one shape with no wallet, which is why these are not compared with it.

### The statements

The p50 of each statement on the quieter machine with no payment beside it, in seconds. The nine are all a reading asks of the ledger after its snapshot.

| Statement | What it reads | 1,000,000 | 5,000,000 | 10,000,000 |
| --- | --- | ---: | ---: | ---: |
| `OPEN_ITEMS` | Every line of an account that is cleared, grouped by its owner | 0.650 | 3.317 | 8.271 |
| `UNBALANCED_ENTRIES` | Every line, summed by entry and currency | 0.588 | 3.011 | 5.908 |
| `ENTRIES` | Every entry, joined to its lines | 0.171 | 1.968 | 5.238 |
| `WALLETS_DIFFERING` | Every line of a wallet, summed by member and joined to `wallet` | 0.180 | 1.612 | 3.128 |
| `DEBITS` | Every line, summed by currency | 0.096 | 0.488 | 1.143 |
| `ACCOUNT_BALANCES_DIFFERING` | Every line of an account with a kept balance | 0.133 | 1.403 | 0.965 |
| `WALLET_BALANCES` | `wallet` alone | 0.004 | 0.024 | 0.027 |
| `RESERVED_DIFFERING` | `wallet` and the open holds | 0.004 | 0.022 | 0.025 |
| `BANK_CLAIMS` | The open claims, none here | 0.000 | 0.000 | 0.000 |
| All nine | | 1.826 | 11.845 | 24.705 |
| The run | | 1.851 | 11.920 | 25.451 |

PostgreSQL has 97 to 99 per cent of a reading, so a build without optimisation was not measured beside it: at a million entries the service has 0.03 seconds of 1.85. Six statements walk `ledger_line` and grow with it, and the first three have three quarters of the time. `ENTRIES` grew 31 times for ten times the entries, and `WALLETS_DIFFERING` 17 times for ten times the wallets, which is what 4 MB of working memory does to a sort that no longer fits. The settings of PostgreSQL were not varied.

### What the numbers say about the time limit

The rule of the design of #1262 is three times the p99 at the size the reading has to reach, rounded up, and at most 60 seconds, so that four of the 300 seconds of a proof are left to the run that pays.

| Entries | p99 on the quieter machine | Three times | Longest p99 of any run | Three times |
| ---: | ---: | ---: | ---: | ---: |
| 1,000,000 | 1.950 | 6 | 4.294 | 13 |
| 5,000,000 | 12.419 | 38 | 46.818 | above 60 |
| 10,000,000 | 27.398 | above 60 | 27.398 | above 60 |

- **The limits of today**, 8 seconds for a reading that is asked for and 25 for a scheduled one, were not changed. A reading of this shape passes 8 seconds between three and four million entries on the quieter machine and near two million on the loaded one. By the rule, 8 seconds are enough for a p99 of 2.6 seconds, which is 1.3 million entries on the quieter machine and fewer than one million on the loaded one.
- **Proposed: 13 seconds for both readings, for a ledger of up to a million entries**, three times the longest p99 measured at that size. It is a proposal until the size is chosen and a run on AWS is compared with it.
- **The reading of the whole ledger ends where three times its p99 pass 60 seconds**, a p99 of 20 seconds. That was between five and ten million entries on the quieter machine, seven to ten million by a straight line between the two, and five million on the loaded one. Past it a payout waits for a reading that checks only what changed, [#687](https://github.com/chrysaor/jaypay-rs/issues/687) to [#690](https://github.com/chrysaor/jaypay-rs/issues/690).
- **Two more numbers bound a reading that is asked for.** `ASKED_RECONCILIATIONS.caller_deadline` is 15 seconds and a reading whose budget with two seconds of headroom does not fit in it is refused with 429 before it starts, which the first run of this test met. The HTTP client between the services waits 10 seconds. A limit of 13 seconds needs a deadline of 15 and a client that waits as long, and a limit above 13 needs both raised.

### What these runs did not measure

- 20 million entries, for the disk, and any size between those in the table.
- A cache that was emptied. Every reading followed another or the making of the ledger.
- PostgreSQL with more working memory or shared buffers, Aurora, and AWS.
- A ledger with open clearing items, holds, claims of the bank, or a mismatch. A reading that finds one builds its findings too.
- Payments that lock what a reading needs. A reading takes no lock, and the payments here wrote rows no other payment wrote.
- More than one reading at a time, and the scheduled reading.

## The kept sum of a large ledger, measured on 2027-01-02

For step 5 of [#689](https://github.com/chrysaor/jaypay-rs/issues/689), decision [0342](decisions/0342-the-ledger-is-verified-from-a-kept-sum-and-what-came-in-since-and-each-day-is-sealed-once.md). The decision to let the sum answer before a payout needs its time beside that of the whole ledger. No product code and no constant was changed by these runs.

### How the kept sum was measured

The test is `a_kept_sum_of_a_large_ledger` under [Running it again](#running-it-again), on the code of `4e463dc9`, built with optimisation. The machine, the PostgreSQL and its settings are those of [the section before](#the-reading-of-a-large-ledger-statement-by-statement-measured-on-2027-01-02), and the ledger has the same groups of four entries. Two things differ. Each entry has the transaction id it would have if it had been posted alone, because an index over one id for a million entries is much smaller than a real one. And the tables are vacuumed after the ledger is made.

- **An increment** is what came in since the root. Half an hour is 90,000 entries, 50 a second. A day has two sizes, because nobody knows the day of the product: 864,000 entries are 10 a second on average, and 4,320,000 are 50 a second without a pause. Two days are 1,728,000 and 8,640,000. The tables were not analysed by hand after an increment came in.
- **No reading works from the sum alone yet.** The scheduled reading reads the whole ledger and then the sum, in one transaction. The time of the sum is therefore the total of its statements in `pg_stat_statements`. **From the sum alone is an estimate**: the statements that read the sum and the increment, and the three of today that stay, `WALLET_BALANCES`, `BANK_CLAIMS` and `RESERVED_DIFFERING`. It leaves out the snapshot, the control and the round trips. With its move, it has the two statements that only a move needs.
- Each row of readings has 10 of them, each sum written and each seal 3, one after another. Before a sum was written again, the accounts were put back as the root left them. A run asked for 270 seconds in place of 25, so that it ended, and then once for the 25 of the product.
- The load average was 2.6 to 5.5 in nearly all of it. It reached 8.4 once at five million with 4,320,000 entries come in, 6.0 at ten million at the end of the largest tail, and 5.1 to 7.7 in the first readings of the second run at five million.

### The reading from the whole ledger and from the sum

Seconds, p50 and then the longest.

| Root | Came in | Load average | The whole ledger | The comparison | Both, the scheduled reading of today | From the sum alone, estimated | With its move, estimated |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1,000,000 | 90,000 | 4.0 to 4.2 | 1.977, 2.006 | 0.752, 0.773 | 2.764, 2.803 | 0.455, 0.462 | 0.760, 0.781 |
| 1,000,000 | 864,000 | 3.8 to 4.0 | 3.311, 3.382 | 4.738, 4.830 | 8.090, 8.252 | 3.893, 3.976 | 4.747, 4.839 |
| 1,000,000 | 1,728,000 | 2.9 to 3.4 | 5.034, 5.162 | 6.423, 6.994 | 11.553, 12.190 | 4.945, 5.509 | 6.431, 7.002 |
| 1,000,000 | 4,320,000 | 3.2 to 4.3 | 10.165, 10.249 | 14.405, 14.743 | 24.680, 24.821 | 11.120, 11.459 | 14.414, 14.752 |
| 5,000,000 | 90,000 | 3.5 to 4.0 | 12.132, 12.307 | 1.750, 1.765 | 13.922, 14.033 | 0.513, 0.546 | 1.800, 1.816 |
| 5,000,000 | 864,000 | 2.9 to 3.8 | 12.685, 13.007 | 6.587, 7.086 | 19.448, 19.938 | 4.779, 5.231 | 6.638, 7.141 |
| 5,000,000 | 1,728,000 | 3.1 to 4.2 | 13.972, 15.337 | 10.102, 10.450 | 24.164, 25.930 | 7.673, 7.928 | 10.154, 10.503 |
| 5,000,000 | 4,320,000 | 4.1 to 8.4 | 18.784, 19.633 | 20.889, 21.593 | 39.760, 41.368 | 16.645, 17.304 | 20.943, 21.651 |
| 5,000,000 | 8,640,000 | 3.4 to 4.0 | 31.192, 32.544 | 32.101, 35.630 | 63.796, 67.688 | 25.660, 28.224 | 32.158, 35.685 |
| 10,000,000 | 90,000 | 3.0 to 3.8 | 20.180, 20.381 | 2.885, 2.943 | 23.107, 23.180 | 0.499, 0.546 | 2.939, 2.994 |
| 10,000,000 | 864,000 | 2.7 to 4.7 | 21.737, 22.044 | 7.162, 7.460 | 29.103, 29.482 | 4.165, 4.448 | 7.215, 7.515 |
| 10,000,000 | 1,728,000 | 2.9 to 5.0 | 27.120, 27.436 | 12.467, 12.577 | 39.729, 40.033 | 8.850, 8.971 | 12.518, 12.627 |

- **For half an hour the sum answers in about half a second at every size**, where the whole ledger takes 2, 12 and 20 seconds.
- **It is the increment that costs**, nearly in proportion: a day of 864,000 entries is 9.6 times half an hour and takes 8 to 9 times as long. An entry of the increment costs more than one of the whole ledger, so a day of 4,320,000 entries over a root of a million takes longer from the sum than from the whole ledger.

After the last increment the sum was moved, 90,000 entries came in, and the ten readings ran beside 50 payments a second. Then a transaction was left open, so that what came in after it was a tail and no increment. The ledger is the one that the rows above left, so it is larger.

| Root | Entries of the ledger | Came in | The whole ledger | The comparison | From the sum alone, estimated | With its move, estimated |
| ---: | ---: | --- | ---: | ---: | ---: | ---: |
| 1,000,000 | 5,410,000 | 90,000, beside payments | 10.649, 10.779 | 1.873, 1.889 | 0.442, 0.464 | 1.882, 1.899 |
| 1,000,000 | 5,500,000 | 90,000 in the tail | 10.606, 10.715 | 1.786, 1.811 | 0.410, 0.419 | 1.796, 1.820 |
| 1,000,000 | 6,274,000 | 864,000 in the tail | 12.093, 13.057 | 6.157, 6.309 | 4.516, 4.643 | 6.170, 6.322 |
| 5,000,000 | 13,730,000 | 90,000, beside payments | 32.009, 32.449 | 8.368, 8.668 | **4.738, 4.810** | 8.427, 8.727 |
| 5,000,000 | 13,820,000 | 90,000 in the tail | 31.723, 31.946 | 7.876, 8.245 | **4.340, 4.385** | 7.935, 8.304 |
| 5,000,000 | 14,594,000 | 864,000 in the tail | 33.653, 35.592 | 10.562, 11.236 | 6.773, 7.364 | 10.626, 11.302 |
| 5,000,000, again, 3 readings | 13,730,000 | 90,000, beside payments | 31.669, 31.746 | 4.078, 4.091 | 0.567, 0.590 | 4.136, 4.152 |
| 5,000,000, again, 3 readings | 13,820,000 | 90,000 in the tail | 31.351, 31.531 | 3.888, 3.904 | 0.549, 0.578 | 3.946, 3.969 |
| 10,000,000 | 11,818,000 | 90,000, beside payments | 27.525, 27.959 | 3.630, 3.710 | 0.658, 0.720 | 3.682, 3.764 |
| 10,000,000 | 11,908,000 | 90,000 in the tail | 27.492, 27.815 | 0.509, 3.472 | 0.534, 0.569 | 0.563, 3.530 |
| 10,000,000 | 12,682,000 | 864,000 in the tail | 29.496, 30.247 | 8.040, 8.244 | 4.775, 4.961 | 8.096, 8.311 |

A tail costs what an increment of its size does. The two rows in bold are the same work at eight times the time, and the next section says why.

### The statements that read the sum

The p50 of each, in seconds. `NEWEST` and `TOTALS_OF_A_SUM` were below a millisecond.

| Statement | What it reads | 1,000,000 and 90,000 | 5,000,000 and 90,000 | 10,000,000 and 90,000 | 10,000,000 and 864,000 |
| --- | --- | ---: | ---: | ---: | ---: |
| `A_WALLET_THAT_CHANGED_DIFFERS` | The new lines of a wallet, joined to the account sums and `wallet` | 0.106 | 0.148 | 0.152 | 1.387 |
| `ENTRIES_SINCE` | The new entries, each joined to its lines | 0.103 | 0.117 | 0.118 | 1.043 |
| `UNBALANCED_ENTRIES_SINCE` | The new lines, summed by entry | 0.051 | 0.049 | 0.050 | 0.681 |
| `OPEN_ITEMS_FROM_A_SUM` | The account sums and the new lines of what is cleared | 0.081 | 0.056 | 0.048 | 0.502 |
| `ACCOUNT_BALANCES_DIFFERING_FROM_A_SUM` | The account sums and the new lines of every merchant | 0.077 | 0.062 | 0.054 | 0.355 |
| `LINES_SINCE` | The new lines, summed by account type | 0.029 | 0.031 | 0.024 | 0.140 |
| `LINES_BALANCE_BETWEEN`, for the move only | The new lines, summed by entry, until one does not add up | **0.306** | **1.288** | **2.438** | 3.060 |
| `ENTRIES_FROM`, for the move only | The entries of the tail | 0.000 | 0.000 | 0.000 | 0.000 |

- **`LINES_BALANCE_BETWEEN` grows with the whole ledger.** Its plan at five and ten million walks the index of `entry_key` over every line and filters by the id, because PostgreSQL expects `NOT EXISTS` to stop at the first row, and in a clean ledger there is none. `UNBALANCED_ENTRIES_SINCE` has the same lines in 0.05 seconds through the index of the id. It is most of the comparison at ten million. In the tail of 90,000 at ten million, at least half of the readings had the other plan and took no time.
- **`ENTRIES_SINCE` can change to a plan that reads every line.** In the rows in bold it took 3.2 seconds in place of 0.13. The connection had just read the increment of 8,640,000 several times, and PostgreSQL then keeps one plan for every value of a prepared statement. That was seen again by hand, as plans that were not run: twelve of them over the large increment, and the next one for 90,000 entries was the kept plan, a hash over all lines. In the second run, with fewer readings, it did not happen. A connection of the product lives for 30 minutes at most, so it takes many readings over a large increment within that time.

### What the sum costs to write, move and seal

Seconds, p50 and then the longest of 3. All have 60.

| Root | Written the first time | Written over the accounts of an older one | Sum of 90,000 moved | Of 864,000 | Of 1,728,000 | Of 4,320,000 | Of 8,640,000 |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1,000,000 | 1.357, 1.385 | 1.587, 1.675 | 0.335, 0.347 | 1.771, 1.809 | 2.832, 2.844 | 6.803, 6.829 | not measured |
| 5,000,000 | 8.464, 8.582 | 11.143, 12.986 | 1.114, 1.126 | 3.222, 3.246 | 5.669, 9.477 | 22.697, 22.742 | 19.211, 19.382 |
| 10,000,000 | 14.532, 14.833 | 16.782, 17.953 | 1.787, 1.792 | 5.646, 5.657 | 6.205, 9.636 | not measured | not measured |

A root is written after a reading of the whole ledger, 1.9, 11.9 and 20.4 seconds here, one each. So a root of ten million takes about 35 seconds from its start, and only the reading has the limit of 25.

| Root | Day of 90,000 sealed | Of 864,000 | Of 1,728,000 | Of 4,320,000 | Of 8,640,000 |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 1,000,000 | 0.278, 0.286 | 0.681, 0.692 | 0.922, 0.931 | 3.104, 3.656 | not measured |
| 5,000,000 | 3.043, 3.053 | 3.599, 3.609 | 4.447, 4.546 | 4.803, 6.826 | 5.889, 5.942 |
| 10,000,000 | 3.281, 3.313 | 4.459, 4.628 | 5.294, 5.456 | not measured | not measured |

With a million wallets, 2.4 to 2.7 seconds of each seal compare every wallet with its account sum. The second count of 8,640,000 entries took 3.0.

`ledger_account_sum` has one row for each wallet and merchant here, because every clearing account nets to zero. Filled once, 101,000 rows take 5.9 MiB and 5.0 MiB of index, and 1,010,000 rows take 58 MiB and 51 to 52 MiB. A root over the accounts of an older one deletes and fills in one transaction, so the table of 1,010,000 rows had 116 MiB and 73 MiB of index after one such root, and 212 to 233 MiB and 83 to 85 MiB after three without a vacuum between them.

### The index of the lines by their transaction id

It took 20.2 bytes a line, a fifth of all indexes of `ledger_line`: 38.6 MiB for two million lines, 193 MiB for ten and 386 MiB for twenty. `CREATE INDEX CONCURRENTLY` with nothing beside it took 2.4 to 2.6 seconds over 12.8 to 13.1 million lines, 4.9 to 5.0 over 25.6 to 26.0 million and 5.7 to 6.0 over 27.9 to 29.5 million. It was not timed on the sizes of the roots.

An entry is the payment of the section before: one entry, two lines, a wallet and a balance in a transaction of its own. 20,000 were written for each of four rounds with the index and four without, in turn. The table has the mean of the four. The first run at five million failed in this part, because its payments emptied a wallet, so its row is from the second run. The wallets have more since.

| Root | Writers | With the index, entries a second | Without | With, ms in the statement | Without |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 1,000,000 | 1 | 2,215 | 2,304 | 0.0781 | 0.0752 |
| 1,000,000 | 8 | 10,192 | 10,207 | 0.1123 | 0.1088 |
| 5,000,000, again | 1 | 2,014 | 1,850 | 0.0918 | 0.0908 |
| 5,000,000, again | 8 | 9,399 | 8,940 | 0.1297 | 0.1262 |
| 10,000,000 | 1 | 2,134 | 2,091 | 0.0877 | 0.0862 |
| 10,000,000 | 8 | 9,236 | 9,684 | 0.1277 | 0.1255 |

The statement took 1 to 4 per cent longer with the index. The rate went either way, by as much as two rounds of one kind differ, so these runs show no slower rate.

### What the numbers say about the limits of the sum

| Root | Came in | One scheduled reading with the 25 seconds of the product |
| ---: | ---: | --- |
| 1,000,000 | up to 1,728,000 | Compared, in 2.8, 7.3 and 11.5 seconds |
| 1,000,000 | 4,320,000 | Read and **not compared**, 16.7 |
| 5,000,000 | 90,000 | Compared, 14.0 |
| 5,000,000 | 864,000, 1,728,000 and 4,320,000 | Read and **not compared**, 17.9, 18.6 and 20.9 |
| 5,000,000 | 8,640,000 | **Timed out**, the whole ledger alone |
| 10,000,000 | 90,000 and 864,000 | Read and **not compared**, 21.6 and 22.4 |
| 10,000,000 | 1,728,000 | **Timed out**, the whole ledger alone |

- **The comparison of today does not fit at ten million entries.** It gets half of what the whole reading leaves of 23 seconds, 1.4 here, and needs 2.9. At five million it fits for half an hour, and not after a day without a move.
- **A sum that is not compared does not move, and then does not recover.** The increment only grows. The rule of 48 hours does not end it: the seal counts the empty interval from the root to the root, agrees, and so confirms the root for another 48 hours. A small ledger whose rows were aged by four days kept its root so. That was run by hand. Only a whole reading that left enough time, or a person, ended it. It was mended since, see [below](#the-comparison-after-the-faults-were-mended).
- **From the sum alone, half an hour fits the 8 seconds of a reading that is asked for**, also by the rule of three times the p99. A day of 864,000 entries takes 3.9 to 5.2 seconds, which is inside the limit and not inside that rule. Two days of them pass 8 seconds at ten million, and a day of 4,320,000 does at every size measured.
- **With its move, a scheduled reading fits in 25 seconds up to 4,320,000 entries**, by 3 seconds at five million, and not at 8,640,000.
- **Every root, move and seal fits in its 60 seconds.** The longest were 18.0, 22.7 and 6.8.

### The comparison after the faults were mended

The runs above found a root that is confirmed without moving, a check that walks the whole ledger and a plan that is kept for every increment, see [the retrospective](retrospectives/2027-01-02-a-sum-that-stood-still-was-confirmed-each-day.md). With the three mended the same test ran again on the same day, with 5 readings a row and each sum and seal once. Seconds, p50 and then the longest:

| Root | Came in | The comparison before | The comparison now | `LINES_BALANCE_BETWEEN` before, p50 | Now | One scheduled reading with 25 seconds |
| ---: | --- | ---: | ---: | ---: | ---: | --- |
| 5,000,000 | 90,000 | 1.750, 1.765 | 0.605, 0.628 | 1.288 | 0.061 | Compared, in 15.1 |
| 5,000,000 | 864,000 | 6.587, 7.086 | 6.163, 8.187 | not listed | 0.740 | Read and **not compared**, 18.5 |
| 10,000,000 | 90,000 | 2.885, 2.943 | 0.506, 0.533 | 2.438 | 0.049 | Compared, in 20.8 |
| 10,000,000 | 90,000, beside payments | 3.630, 3.710 | 0.613, 0.630 | not listed | 0.070 | not run |
| 10,000,000 | 864,000 | 7.162, 7.460 | 4.686, 4.704 | 3.060 | 0.681 | Read and **not compared**, 22.4 |

- **The comparison of half an hour no longer grows with the ledger**, and fits at ten million entries.
- **A day without a move still does not fit at five and ten million**, because the whole ledger is read first. The sum then stands still until its 48 hours end, and the next whole reading over a clean journal builds a new root.
- At five million, a build and other tests ran on the machine during part of the first two rows, and the load average was up to 6.7. Those two rows are slower than they would be alone.
- The increments after 8,640,000 entries, where one plan was kept, were not run again. A test looks at the plans PostgreSQL keeps.

### What these runs did not measure

- A reading from the sum alone. Its time is a total of statements until step 6 is built.
- A day of 4,320,000 entries over a root of ten million, and two such days over one of a million, for the disk and the time.
- The index built on two, ten and twenty million lines, or beside payments, and a seal or a move beside payments.
- A ledger that was loaded into another server. Its tail was measured as one that an open transaction holds.
- An increment that leaves clearing items open, a mismatch, and the readings that then name the accounts.
- A cache that was emptied, PostgreSQL with other settings, 20 million entries, Aurora and AWS.

## What is open

- The look that judges the days read again takes 30.5 seconds for four million items, with the row of `cash_pass` held, and has 180. It was not measured above that size, with open lines, or with one day of more than 54,000 matches, see [the look that judges the days read again](#the-look-that-judges-the-days-read-again).
- The database still walks every unpaid payment for the counts, each 30 seconds and for each page of the list, 0.7 to 1.2 seconds for 94,000 of them in a debug build. What payment-service holds of them no longer grows with their number, [#449](https://github.com/chrysaor/jaypay-rs/issues/449). It was not measured in a container of 64 MiB.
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

The two judgements of the bank on made days run without the stack, from `backend/`:

```
CASH_DAYS=45 CASH_DAYS_SEEDS=20 cargo test -p money-service --test cash_pass seeded -- --test-threads 4
```

The payouts of [#735](https://github.com/chrysaor/jaypay-rs/issues/735) are measured the same way, without the stack and with a PostgreSQL of their own, by tests that run short in every `cargo test` and long when these variables are set. Each prints lines that begin with `measured`. The four that measured the grant of a payout of one payment, `measured::every_grant`, `measured::no_grant`, `measured::a_payout_whose` and `measured::a_ledger_process_ended` of `payout_obligations`, were deleted with that grant, decision [0325](decisions/archive/0.23.0/0325-a-merchant-is-paid-by-batch-and-in-no-other-way.md). Their numbers above stay as they were measured, and they run at [a03c3fea](https://github.com/chrysaor/jaypay-rs/commit/a03c3fea). The grant of a batch is measured in their place by `grant_measured` of `payout_batches`, [#734](https://github.com/chrysaor/jaypay-rs/issues/734). Run one at a time on a quiet machine, from `backend/`, with `-- --test-threads 1 --nocapture` after each command:

```
PAYOUT_BATCH_RATES=5,10,20 PAYOUT_BATCH_SECONDS=30 PAYOUT_BATCH_TOGETHER=500 PAYOUT_BATCH_IN_FLIGHT=32 cargo test -p money-service --test payout_batches grant_measured::every_batch
PAYOUT_BATCH_SIZES=1,100,1000,10000 PAYOUT_BATCH_OF_EACH_SIZE=10 cargo test -p money-service --test payout_batches grant_measured::the_grant_of_a_batch
PAYOUT_BATCH_STOP_RATE=20 PAYOUT_BATCH_STOPS=100 cargo test -p money-service --test payout_batches grant_measured::no_batch_is
PAYOUT_BATCH_ROUND_RATE=10 PAYOUT_BATCH_ROUNDS=5 PAYOUT_BATCH_ROUND_EVERY_SECONDS=12 PAYOUT_BATCH_LEDGER_ENTRIES=1000000 cargo test -p money-service --test payout_batches grant_measured::a_batch_refused
PAYOUT_BATCH_RATE=10 PAYOUT_BATCH_SECONDS=60 PAYOUT_BATCH_UNANSWERED_EVERY=20 PAYOUT_BATCH_UNRESOLVED_WAIT_SECONDS=30 cargo test -p money-service --test payout_batches grant_measured::a_batch_the_bank
PAYOUT_BATCH_PROCESS_ENDS=9 cargo test -p money-service --test payout_batches grant_measured::a_ledger_process_ended
PAYOUT_BATCH_RESTORES=3 PAYOUT_BATCH_LEDGER_ENTRIES=1000000 cargo test -p money-service --test payout_batches grant_measured::a_ledger_restored
PAYOUT_PROCESS_ENDS=6 cargo test -p money-service --test reconciliation_runs a_ledger_process_ended
RECONCILED_ENTRIES=1000000 cargo test -p money-service --test reconciliation_scope a_large_ledger
RECONCILED_ENTRIES=5000000 RECONCILED_WALLETS=1000000 RECONCILED_MERCHANTS=10000 RECONCILED_READS=30 RECONCILED_PAYMENTS_A_SECOND=50 RECONCILIATION_BUDGET_SECONDS=900 cargo test --release -p money-service --test reconciliation_scope the_statements_of_a_reading -- --nocapture
RECONCILED_ENTRIES=5000000 RECONCILED_WALLETS=1000000 RECONCILED_MERCHANTS=10000 RECONCILED_READS=10 KEPT_SUM_INCREMENTS=90000,864000,1728000,4320000,8640000 KEPT_SUM_TAILS=90000,864000 KEPT_SUM_WRITES=3 KEPT_SUM_INDEX_ROUNDS=4 KEPT_SUM_PAYMENTS=20000 cargo test --release -p money-service --test reconciliation_scope a_kept_sum_of_a_large_ledger -- --ignored --nocapture
CASH_JUDGED_DAYS=40 CASH_JUDGED_MATCHES=500000 CASH_JUDGED_OPEN=0 cargo test -p money-service --test cash_pass measured
```

| Test | What it does | What the long run changes |
| --- | --- | --- |
| `grant_measured::every_batch` | Asks batches through two instances of banking-service and of the ledger at each rate and then together, with the delivery workers of banking-service beside them, and compares the reservations, the charges and the transfers | The rates, the seconds at each, the batches asked together, the requests in flight and `PAYOUT_BATCH_PAYMENTS` in a batch |
| `grant_measured::the_grant_of_a_batch` | Asks batches of each size one after another | The sizes and the batches of each |
| `grant_measured::no_batch_is` | Stops and lifts everyone over HTTP beside grants and counts the reservations between the two commits by `track_commit_timestamp` and by revision | The rate, the stops, `PAYOUT_BATCH_STOP_HELD_MS` and `PAYOUT_BATCH_STOP_APART_MS` |
| `grant_measured::a_batch_refused` | Runs the scheduled reconciliation of two instances beside grants and asks a refused batch again | The rate, the rounds, the seconds between them and the entries of the ledger |
| `grant_measured::a_batch_the_bank` | Leaves every nth batch without an answer of the bank, watches the unresolved amount, fills the limit and frees one batch by its evidence | The rate, the seconds, the share and the wait |
| `grant_measured::a_ledger_process_ended` | Kills a ledger process before, inside and after the commit of a grant that banking-service asked for | How often |
| `grant_measured::a_ledger_restored` | Copies the database of the ledger by a dump, starts a ledger on it and asks for grants before and after the incarnation is replaced | How often, and the entries of the ledger |
| `a_ledger_process_ended` of `reconciliation_runs` | Starts the ledger as a process of its own, pauses it by a trigger before or inside the commit of the lift by reconciliation, or holds its answer back after the commit, and kills it there | How often each commit is ended. The boundaries follow each other: inside the commit, before it, after it |
| `a_large_ledger` | Reconciles a ledger made by SQL with 0, 1, 100 and 101 merchants that differ | The entries, of two lines each, and `RECONCILIATION_BUDGET_SECONDS` when the read takes longer than the 8 seconds of a read asked for |
| `the_statements_of_a_reading` | Makes a ledger of top-ups, their settlements and payments from wallets by SQL, a million entries in a transaction, reads it over the endpoint one reading after another and takes the time of each statement from `pg_stat_statements`, alone and then beside payments written at a steady rate | The entries, the wallets, the merchants, the readings, the payments a second and `RECONCILIATION_BUDGET_SECONDS`, which also becomes the deadline of the caller |
| `a_kept_sum_of_a_large_ledger` | Makes the same ledger with a transaction id for each entry, writes a root, lets each increment come in and reads it both ways, moves and seals it, then reads beside payments and with a tail, and writes payments with and without the index of the lines. It is ignored in every other run. With these values it takes 70 minutes and up to 12 GB of disk | The entries, wallets, merchants, readings and payments a second as above, the increments since the root, the tails, how often each sum and seal is written, and the rounds and payments with and without the index. `RECONCILIATION_BUDGET_SECONDS` is 270 and has to stay below the 300 of a transaction |
| `cash_pass measured` | Plays days from a seed, adds matches that close two items each and open lines by SQL, and looks until the days read are judged again, at most eight times, timing each look and the longest statement of its judgement, with the lease of 180 seconds | The days, the matches and the open lines |

A lift that was ended before its commit answers `PAYOUT_LIFT_NOT_ENDED` for a minute, so each such end takes a minute. The bank is not called by any of these. The matches of `cash_pass measured` are rows no flow wrote, placed behind the walk of the entries, and every tenth lies across two days.
