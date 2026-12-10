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

The cgroup files and the pressure are read by a container of the PostgreSQL image of the stack with `/sys/fs/cgroup` of the virtual machine mounted read-only, because the images of the services have no shell. When a second with fewer than half the completions or a silent PostgreSQL was found, the JSON report keeps the samples of PostgreSQL, the pressure and the memory from 5 seconds before it to 5 seconds after it, under `samples.around` of the step. The time of a read of the reader and of a send to Kafka is not measured, [#474](https://github.com/chrysaor/jaypay-rs/issues/474).

With PostgreSQL stopped by `docker pause` for 5 seconds during a step of 160 top-ups a second, the report said `from second 39 for 6 seconds fewer than half completed, 0 in the lowest second` and `PostgreSQL gave no sample from second 39.29 for 5.19 seconds`, and kept 45 samples of PostgreSQL and 62 of the pressure and of each memory around it. The peak of money-service in that run was 21.1 MiB of its 64, read from `memory.peak`.

The time of the claim of an outbox row is not measured, because the stack does not load `pg_stat_statements`.

After the last step it asks `GET /ledger/reconciliation` of money-service. The run fails when the ledger and the wallets differ.

The gateway limits the requests of one address only on Kubernetes, so the numbers below are without a rate limit.

## The baseline of 2026-12-09

Measured on `develop` at `7d68b8e`, release build, every service with one instance and the limits of `infra/docker/compose.yaml`. The machine: an arm64 Mac with 14 cores, Docker in a VM with 6 cores and 21.5 GiB. 40 customers, 60 seconds a step. The client ran on the same machine.

### Top-up

| Started a second | Completed a second | p50 | p95 | p99 | Failed | Unfinished | Follows |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 5 | 4.97 | 0.247 s | 0.629 s | 2.281 s | 0 | 0 | yes |
| 10 | 10 | 0.251 s | 0.486 s | 0.51 s | 0 | 0 | yes |
| 20 | 19.85 | 0.259 s | 0.496 s | 0.522 s | 0 | 0 | yes |
| 40 | 39.95 | 0.263 s | 0.508 s | 0.533 s | 0 | 0 | yes |
| 80 | 79.83 | 0.222 s | 0.519 s | 0.556 s | 0 | 0 | yes |
| 160 | 159.08 | 0.123 s | 0.353 s | 0.495 s | 0 | 0 | yes |
| 320 | 116.68 | 43.634 s | 46.002 s | 46.43 s | 0 | 0 | no |

The stack follows 160 top-ups a second. At 320 it completed 117 to 138 a second over three runs and a top-up took more than 40 seconds, but none failed and none stayed open.

What stops it is the senders of the outbox of money-service: 10222 messages waited at once, while PostgreSQL used 3 of 6 cores, money-service 0.7 of a core and the pool 7 to 10 of its 10 connections. The messages that waited were the calls of the saga steps, about 5,000 of each of `check-membership`, `check-registered-bank-account` and `request-firm-banking`, and at most 314 of `wallet-recharged`. At most two rows were leased at one moment. money committed 2088.5 transactions a second at 160 top-ups a second, 13 for each top-up, and `outlast_outbox` held 55,522 dead rows after the last step. See [#450](https://github.com/chrysaor/jaypay-rs/issues/450).

Below 160 a second the 95th percentile stays at 0.5 seconds whatever the rate. That is the poll interval of the senders, 500 ms.

### Payment

Measured with `jit = off` set by hand in PostgreSQL, because with JIT, the default of that day, PostgreSQL was killed before payment-service reached its limit, see below. The stack runs without JIT since [#448](https://github.com/chrysaor/jaypay-rs/issues/448), and the run of the default configuration is below the table.

| Started a second | Completed a second | p50 | p95 | p99 | Failed | Unfinished | Follows |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 10 | 10 | 0.01 s | 0.019 s | 0.025 s | 0 | 0 | yes |
| 20 | 20 | 0.009 s | 0.017 s | 0.127 s | 0 | 0 | yes |
| 40 | 40 | 0.008 s | 0.013 s | 0.019 s | 0 | 0 | yes |
| 80 | 79.98 | 0.006 s | 0.011 s | 0.017 s | 0 | 0 | yes |
| 160 | 147.7 | 0.007 s | 0.016 s | 0.051 s | 736 | 0 | no |

The stack follows 80 payments a second. At 160, payment-service reached 99.99 % of its memory limit of 64 MiB and started again, and the 736 requests that failed got no answer while it was away. At 80 a second it already used 85 % of the limit. See [#449](https://github.com/chrysaor/jaypay-rs/issues/449).

With the default configuration after [#448](https://github.com/chrysaor/jaypay-rs/issues/448), which starts PostgreSQL with `jit=off`, a run to 80 a second on 2026-12-09 killed no process of PostgreSQL:

| Started a second | Completed a second | p50 | p95 | p99 | Failed | Unfinished | Follows |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 10 | 10 | 0.012 s | 0.024 s | 0.036 s | 0 | 0 | yes |
| 20 | 20 | 0.01 s | 0.02 s | 0.031 s | 0 | 0 | yes |
| 40 | 40 | 0.008 s | 0.017 s | 0.04 s | 0 | 0 | yes |
| 80 | 79.98 | 0.007 s | 0.017 s | 0.031 s | 0 | 0 | yes |

### Remittance between two members

Measured with `jit = off` set by hand in PostgreSQL, which is the configuration of the stack since [#448](https://github.com/chrysaor/jaypay-rs/issues/448).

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

### What the runs found beside the numbers

| Found | When | Issue |
| --- | --- | --- |
| With JIT, PostgreSQL was killed at its limit of 512 MiB and recovered for about 7 seconds. Backends that used JIT kept about 20 MiB each: 311 MiB of anonymous memory with `jit = on`, 166 MiB with `jit = off`, under the same load | 20 to 80 payments a second, three times | [#448](https://github.com/chrysaor/jaypay-rs/issues/448), fixed: PostgreSQL runs with `jit=off` |
| payment-service and remittance-service reach 64 MiB and start again | 160 payments, 320 remittances a second | [#449](https://github.com/chrysaor/jaypay-rs/issues/449) |
| The senders of the outbox are the limit of top-ups | 320 top-ups a second | [#450](https://github.com/chrysaor/jaypay-rs/issues/450) |
| The outbox read all of its table for each message when PostgreSQL had analyzed it empty, and four senders wrote two commits for a message | 320 top-ups a second | [#461](https://github.com/chrysaor/jaypay-rs/issues/461), fixed: see the top-ups of 2026-12-10 below |
| Settlement skips its run, because `GET /ledger/merchants` times out | 160 payments a second | [#451](https://github.com/chrysaor/jaypay-rs/issues/451), fixed: the read joins only the lines it sums. With it and [#457](https://github.com/chrysaor/jaypay-rs/issues/457), 80 payments a second were followed with a p99 of 0.049 seconds and no run of settlement was skipped; the build before followed 20 and skipped three runs |

A restart of the connections of PostgreSQL is short, and a sign-up is refused a little longer. With one backend killed by hand while a sign-up ran every second, PostgreSQL took connections again after 1.8 seconds, and three sign-ups in 4 seconds were answered 503 `ACCOUNTS_NOT_AVAILABLE`. The two after the recovery failed because the pool of Keycloak handed out connections that the restart had closed, and Keycloak answered 500 for each until they were gone. A pool that checks a connection before it hands it out would make that shorter. The services of this repository do that, they ping an idle connection first.

After every run the ledger and the wallets agreed: difference 0, no unbalanced entry, no wallet that differs.

## The top-ups of 2026-12-10, with one sender that carries 16 steps at once

`outlast` 0.3.0, decision [0124](decisions/0124-one-sender-carries-sixteen-steps-of-a-top-up-at-once.md), on the same machine, empty volumes, one instance. The database of money-service committed 6.8 times for a top-up at 160 a second, 13.1 before, and wrote 30 rows as before.

All 28 containers, before a top-up woke the sender, the worst of three runs for each step:

| Started a second | Completed a second | p50 | p99 | Failed | Follows |
| --- | --- | --- | --- | --- | --- |
| 160 | 158.7 | 0.234 s | 0.581 s | 0 | yes |
| 320 | 318.05 | 0.092 s | 1.256 s | 0 | yes |
| 400 | 277 | 13.48 s | 18.924 s | 0 | no |

The 13 containers of the top-ups, with the sender woken by each top-up, one run:

| Started a second | Completed a second | p50 | p95 | p99 | Failed | Follows |
| --- | --- | --- | --- | --- | --- | --- |
| 80 | 80 | 0.006 s | 0.01 s | 0.019 s | 0 | yes |
| 160 | 159.98 | 0.007 s | 0.013 s | 0.028 s | 0 | yes |
| 240 | 239.98 | 0.006 s | 0.018 s | 0.034 s | 0 | yes |
| 320 | 319.98 | 0.009 s | 0.027 s | 0.054 s | 0 | yes |

Two more runs on those containers, on the data the runs before left: 400 a second were followed in one, 399.52 completed with a p99 of 0.316 s, and not in the other, 377.32 with 3.808 s. 480 and more were not followed for a whole step.

Not solved: money-service that had been idle and got 320 top-ups a second at once was killed at its limit of 64 MiB in three of about ten such runs. At 256 MiB it held 19 MiB with 17,000 top-ups behind and was not killed in eight runs, so what filled its memory is not known, [#449](https://github.com/chrysaor/jaypay-rs/issues/449). What stops 400 a second is not known either. A pool of 30 connections in place of 10 changed nothing.

## The top-ups of 2026-12-11, with a limit on the work at once and the notices read from the events

A stack on empty volumes, one instance of each service, `make up STACK=top-up`, built with the limit of 64 requests at once, [#468](https://github.com/chrysaor/jaypay-rs/issues/468), and with the notice of a top-up read from the events of its wallet by a relay, [#159](https://github.com/chrysaor/jaypay-rs/issues/159). Two runs of three steps:

| Top-ups a second | Completed a second | p50 | p95 | p99 | Failed | Open | Follows |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 100 | 99.98, 100 | 0.006 s | 0.013 s, 0.011 s | 0.024 s, 0.018 s | 0 | 0 | yes |
| 300 | 299.98, 299.98 | 0.009 s | 0.038 s, 0.034 s | 0.103 s, 0.061 s | 0 | 0 | yes |
| 600 | 389.08, 274.3 | 15.5 s, 27.0 s | 21.3 s, 34.0 s | 21.4 s, 34.4 s | 0 | 0 | no |

money-service was not restarted in either run and refused 83 and 300 requests. The wallets and the ledger agreed after both. The stack follows 300 top-ups a second, where the runs of 2026-12-10 followed 160. What stops it at 600 was not looked for.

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

## Running it again

```
make images && make up
make load LOAD_ARGS="--scenario top_up --rates 5,10,20,40,80,160,320"
make load LOAD_ARGS="--scenario payment --rates 10,20,40,80,160"
make load LOAD_ARGS="--scenario remittance --rates 5,10,20,40,80,160,320"
```

`make up STACK=top-up` starts only what the top-ups use: the gateway, membership-service, banking-service, money-service and Prometheus, with Keycloak, PostgreSQL, Kafka, Vault and the collector they depend on, 13 containers in place of 28. The sites, the other services, Grafana and Alertmanager do not run, so `make smoke` and `make e2e` do not pass on it. Use it when only top-ups are measured, and say in the numbers which stack ran.

A run leaves its members and every request it made in the databases, 19,200 requests for one step at 320 a second. Start from empty volumes when the numbers are compared with these.
