# 0267. The checks against the ledger run in a process of their own

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

The three checks against the ledger are scheduled jobs of the service that owns the data, [0260](0260-a-scheduled-job-starts-once-in-a-slot-and-a-pause-ends-its-open-run-incomplete.md). Until this decision a worker inside wallet-service, remittance-service and payment-service looked every minute and went on with the open pass. That worker shared the memory limit of 64 MiB, the pool of ten connections, the restarts and the rollouts of the pod with the requests of the service.

One measurement ran on the local cluster on 2026-12-26, with the checks inside the services: about 20,000 top-ups, 20,000 remittances and 20,000 payments were stored while the checks were paused, then each check ran once under five requests a second of each of the three flows.

| | What it showed |
| --- | --- |
| Requests | While PostgreSQL answered, the p99 of the requests during a pass was that of the minutes without a pass: 15 ms, 23 ms and 20 ms for a top-up, a remittance and a payment. The quiet minutes differed from each other by up to 20% |
| Pods of the services | 33% to 42% of the memory limit during a pass, 2 to 3 MiB more than before it. No restart |
| Pool of the services | No caller waited while PostgreSQL answered |
| PostgreSQL | Used 93% to 98% of its limit of 512 MiB before any pass, and the kernel killed it twice, each time a few seconds after a pass began. The requests then took 5 seconds, 270 callers got no connection, and money-service reached 99% of its limit |
| The passes | 12.5 seconds for the top-ups, 71 seconds for the remittances with the restart of PostgreSQL in it, 1.8 seconds for the payments |

It did not show what a pass costs the requests of its own pod. The passes were short, so the p99 during the pass of the top-ups stands on 63 requests. The pass of the payments compared no payment, because a pass compares the payments up to the place the pass before reached, so the cost of that comparison was not measured. What failed was PostgreSQL, which both ways read alike, and its limit is the matter of [#457](https://github.com/chrysaor/jaypay-rs/issues/457).

PostgreSQL gives 197 connections, `max_connections=200` less the 3 it keeps for a superuser, and the workloads of an environment held 180 of them while a rollout ran the old and the new pod of each service, see [system-reference.md](../system-reference.md#what-every-service-shares).

## Options

- The checks stay in the service. Nothing new to run, and the requests and the pass share a pod.
- A second Deployment of the same image runs only the check, and the service runs none.
- A Kubernetes CronJob for each check. A pass that outlives its slot and a pause would need the lease and the rules of [0260](0260-a-scheduled-job-starts-once-in-a-slot-and-a-pause-ends-its-open-run-incomplete.md) again around the CronJob, so it was not built.

## Decision

The owner decided, after the measurement, that the checks run apart. The measurement did not ask for it: it showed no harm of a pass to the requests of its pod. The reasons are those of the structure. A pass that reads a whole table and a request of a customer do not share a memory limit, a pool or a restart any more, and the check is deployed, restarted and scaled without the service.

- wallet-service, remittance-service and payment-service know the command `jobs`, as in `wallet-service jobs`. A process started with it applies the migrations of the service, starts the check and nothing else, answers `/health` and `/metrics` on port 9080 and does not listen on 8080. It reads `DATABASE_URL`, `DATABASE_PASSWORD` and `SERVICE_MONEY_URL` and none of the other settings of the service.
- A service started without a command starts no check. There is no setting that puts the check back into it.
- The process is the same service: the same image, the same database, the same migrations, the same service account, and so the same caller name at money-service. It is not a ninth service.
- The chart `service` renders the Deployment `<service>-jobs` and a Service of that name with the management port for a service whose values hold `jobs.replicas`. `local`, `dev` and `prod` set 1 for the three services, and Compose runs `wallet-service-jobs`, `remittance-service-jobs` and `payment-service-jobs`. Each has a pool of 2 connections, the smallest a service takes, and the memory limit of the service.
- The network policies come from `make network-policy` as those of every workload: to PostgreSQL, to money-service, to the collector, and from Prometheus to the management port. `make verify` compares the caller with `backend/libs/common/callers.json` by the service account of the pod, not by its name.
- The routes of the job, of the passes and of the findings stay with the service, and so do the gauges of the check, which the service reads from the database. The process of the jobs learns of a pause, a resume and a request to run from the rows of `scheduled_job` and nothing else.
- Prometheus scrapes the three processes under `service="<service>-jobs"`. `ServiceDown` tells of one that is not there after two minutes, and the alert that a check did not run, as `WalletTopUpsNotCheckedAgainstTheLedger`, fires two hours after the last whole pass whether the process is slow, stopped or was never deployed, because the service still reports that time.

Two processes of the jobs, or one beside a service of a build that still ran the check itself, begin one pass in a slot and end it once: the lease and the slot of [0260](0260-a-scheduled-job-starts-once-in-a-slot-and-a-pause-ends-its-open-run-incomplete.md) are in the database and do not ask who looks.

## What we gave up

Three more pods, each with a request for 64 MiB, and three more things to deploy and to watch in every environment.

Twelve more connections while rollouts run: the workloads of an environment can hold 192 of the 197. A second pod of each `<service>-jobs` makes it 198, which `make verify` refuses in `local`, `dev` and `prod`. More than one pod needs a smaller pool somewhere or a larger `max_connections` first, and one pod means that a check waits for a new pod when its node goes.

A service without its process of the jobs checks nothing, and only the two alerts above tell. Before, the check came with the service.

The decision does not rest on a number. The processes ran on the local cluster on 2026-12-27, after it, with 1 GiB for PostgreSQL and other tests on the same machine, so the latency of that run is not compared with the first. It showed that they work: each used 5 MiB of its 64 at most and one of its two connections, a pass of the payments compared 18,378 of them in 2.0 seconds, and the requests of the customers were answered while no process of the jobs ran.

A process that is killed keeps its pass for the rest of the lease of five minutes. In that run the next process took the pass of the top-ups over and ended it 317 seconds after the kill.

No test starts the binary with `jobs` and looks at its ports, because a test that binds 9080 of the machine fails beside any other stack. The command hands `server::work` a database and no routes, and that function listens on the management port only.

## When to decide again

When a pass needs more than one pod to end in its hour, or when the connections of PostgreSQL are divided again.

## Links

- [#1038](https://github.com/chrysaor/jaypay-rs/issues/1038), [#457](https://github.com/chrysaor/jaypay-rs/issues/457)
- [0260](0260-a-scheduled-job-starts-once-in-a-slot-and-a-pause-ends-its-open-run-incomplete.md), [0098](archive/0.15.0/0098-a-pool-of-ten-connections-per-service-and-a-wait-of-three-seconds.md)
- [Runbook](../runbooks/scheduled-jobs.md#where-the-checks-run)
