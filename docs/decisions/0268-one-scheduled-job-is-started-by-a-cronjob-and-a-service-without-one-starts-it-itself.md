# 0268. One scheduled job is started by a CronJob, and a service without one starts it itself

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

A scheduled job starts once in a slot of the clock of the database, holds a lease while it runs and is paused, resumed and asked to run by staff, [0260](0260-a-scheduled-job-starts-once-in-a-slot-and-a-pause-ends-its-open-run-incomplete.md). The three checks against the ledger are such jobs, and each runs in a process that stays up and looks once a minute, [0267](0267-the-checks-against-the-ledger-run-in-a-process-of-their-own.md). That decision did not build a CronJob for a check, because a pass outlives its slot.

The owner asked for one job that Kubernetes starts, to learn what a CronJob needs around it before any other job moves. `forget-handled-recharges` of money-query-service was chosen: every hour it deletes the records of `outlast_inbox` that are older than 30 days, [0022](archive/0.11.0/0022-ended-sagas-and-handled-messages-are-kept-30-days.md). It moves no money, a deletion that runs twice deletes nothing the second time, and an hour without it costs only rows. Until this decision each instance of the service deleted on a timer of its own, without a lease, a record of a run or a way to pause.

Two things had to be answered before the code.

- Compose runs no CronJob. A service that only waits for one would never delete there.
- The lease has to hold while a batch deletes. `outlast::inbox::forget` takes any executor of sqlx, so a batch runs on the connection of the transaction that checked the lease, and outlast did not change.

## Options

For the place that has no CronJob:

- A process of the jobs for money-query-service in Compose, as the three checks have. One more container, one more target of Prometheus and one more pool for a deletion of a few rows an hour.
- A container in Compose that runs the command once and ends. It would delete at `make up` and never again, and `docker compose up --wait` would need every service to wait for it.
- The service starts the job itself unless it is told that something else does. One setting, and the same admission and lease either way.

For the run itself:

- Keep the timer of each instance and add only the CronJob. Two ways to delete, one of them without a record.
- Make the deletion a scheduled job with a table of runs of its own, and let the CronJob and the service both go through it.

## Decision

`forget-handled-recharges` is a scheduled job of money-query-service, one run in each hour from five minutes past, and in a cluster a CronJob starts it.

- **The job.** Migration 0011 adds `scheduled_job`, `scheduled_job_change` and `scheduled_job_run` to the database `money_query`. A run of the timer has its slot in `slot_start`, and two unique indexes allow one open run of a job and one run of a slot. A run deletes batches of 1,000 records. Each batch is one transaction that first extends the lease of the run on its row and deletes only when the lease is still its own, so an instance that lost the lease deletes nothing more. A run ends `DONE` when a batch found nothing, `STOPPED` when a pause or the end of its process stopped it after the batch it was in, and `FAILED` with the reason when a batch failed. A lease is 120 seconds.
- **A run that was cut.** A run whose process died stays open with its lease. The next start after the lease ran out takes the same run and goes on. That start begins no second run, so the slot it came for has none, and the run after it records in `slots_passed_over` how many slots had none. Nothing fills a slot afterwards: the next run deletes all that is old by then.
- **The command.** `money-query-service forget-handled-recharges` applies the migrations, opens one connection, looks once and ends with 0, also when the job is paused or the slot has its run. On SIGTERM it closes the run as `STOPPED` after the batch it is in. It reads `DATABASE_URL` and `DATABASE_PASSWORD` and none of the other settings of the service, and listens on no port.
- **The CronJob.** The chart `service` renders the CronJob `<service>-<job>` for a service whose values hold `scheduledJob.name` and `scheduledJob.schedule`: `timeZone: Etc/UTC`, `concurrencyPolicy: Forbid`, `startingDeadlineSeconds: 600`, `backoffLimit: 0`, `activeDeadlineSeconds: 3000`, one kept Job of each outcome, the service account of the service, and no token of the Kubernetes API, mounted or projected. `local`, `dev` and `prod` set `5 * * * *`.
- **The setting.** `SCHEDULED_JOBS_HERE` says whether the service starts its scheduled jobs itself. It is `true` unless it is set, and any value but `true` and `false` stops the start. The chart sets `false` on the Deployment of a service with `scheduledJob`, and Compose sets `true`. A service that starts the job looks once a minute as a worker under the name of the job. A CronJob beside such a service is not harmful, because both pass the same admission, and `make verify` still refuses it.
- **The routes.** money-query-service answers `/money/query/jobs` and the five routes under it from the common module, the gateway forwards them with the roles of the other jobs, and the Scheduled jobs page of the admin console shows the job, also in an environment where the service starts it.
- **The checks.** `scripts/verify/scheduled_jobs.py` reads the period and the offset from `FORGET_EVERY` and `FORGET_AFTER_THE_HOUR` of `backend/services/money-query-service/src/lib.rs` and fails `make verify` when the schedule of a rendered CronJob is another minute or not hourly, when the time zone is not UTC, when two pods may run at once, when the pod has a token of the Kubernetes API, when the image is not that of the service, when the service starts the job too, when the service leaves the job to a CronJob that is not rendered, and when the service of Compose does not start it. The count of the connections takes a CronJob as one connection, and the network policies admit its pod at PostgreSQL and at the collector and at no other workload. Egress stays open for it as for every pod, see [deploy/README.md](../../deploy/README.md).

The clock of the cluster only wakes the pod. Whether a run starts is decided on the clock of the database, as for every scheduled job.

### The other scheduled jobs

This record moves one job and decides for the others that they stay where they are.

- **The three checks against the ledger** stay in the process of their own beside their service, decision [0267](0267-the-checks-against-the-ledger-run-in-a-process-of-their-own.md). No CronJob starts them: a pass runs for minutes over many turns and asks the ledger, and a look once a minute takes a pass up again within the minute.
- **Every other periodic work** stays a worker inside its service, as it is in 0.22.0. None of it becomes a scheduled job or a CronJob with this record.
- **A second CronJob** is decided again before it is made, see below. One job is the trial, and it does not make the CronJob the way of every job.

### What the page shows of a run

The answer of a job, for the four jobs alike, holds the run that ended last, `lastRun`, and the Scheduled jobs page shows who started it, how it ended and how long it took. Each job reads it from its own table in the transaction that reads its state: the three checks from the table of their passes, the deletion from `scheduled_job_run`. No table and no column is added.

A job is `OVERDUE` when it is not paused, no run is open, the run before started before the slot of now, and that slot began 600 seconds ago or longer on the clock of the database. The 600 seconds are the `startingDeadlineSeconds` of the CronJob: after them no start comes for the slot. The first three conditions are the ones under which the admission starts a run of the timer, so `OVERDUE` says that a start would have begun a run and none came. Three cases are left out, because a start may have come and gone away rightly:

- **A job that never ran.** A new environment has no run to be late after, and a CronJob made in the middle of an hour starts nothing until the next.
- **A slot in which a pause ended.** The start of the slot found the pause. A service looks again a minute later, a CronJob an hour later.
- **A slot in which a run ended**, as a run of the slot before that a later start took up. That start begins no second run.

A run that staff started in the slot stands for the slot, as in the admission, because it started after the slot began. A slot that was left out and gets no run shows as overdue in the slot after it. Nothing is stored and nothing alerts: the word is for the reader of the page.

## What we gave up

One setting that exists for the place without a CronJob. It is the kind of switch [0267](0267-the-checks-against-the-ledger-run-in-a-process-of-their-own.md) refused for the checks. Here the other ways cost a container or leave Compose without the deletion.

The page shows the open run and the last that ended, and no list of the runs before. The design names a route for them, and it is not built: the passes of the checks have their pages, and the runs of the deletion are read with SQL.

A CronJob looks once an hour and a service once a minute. In a cluster a run that staff asked for starts at the next wake of the CronJob, up to an hour later, and a pause ends an open run at its next batch but a paused slot is simply not run. A run that was cut is taken up an hour later, and the slot of that wake gets no run.

When the clock of the cluster is ahead of the clock of the database by more than the start of the pod takes, the pod of :05 finds that the slot has not begun and ends without a run. The five minutes after the hour do not help here, because the slot itself begins at :05. The next wake records the slot in `slots_passed_over`.

Nothing scrapes the pod of the CronJob, and no alert fires for a Job that failed or for a deletion that did not run. The page shows the last change, the run that ended last with its failure, a slot without its run as `OVERDUE`, an open run that does not move as `STALLED`, and the table holds every run with its result. A deletion that is late costs rows of `outlast_inbox` and no total.

`scheduled_job_run` is a second way to record runs beside the tables of the passes of the three checks. It is for a job that has no record of its own, and the checks do not use it.

### What the local cluster showed

The CronJob ran on the local cluster of one node on 2026-12-26, for one hour. `make k8s-up` changed no tracked file, every Application was Synced and Healthy, the pods of the CronJob were admitted, and `make k8s-smoke` passed. The three pod rules warn on the local cluster and refuse nothing there, decision [0165](archive/0.20.0/0165-the-environment-repository-refuses-a-pod-that-breaks-a-pod-rule-and-this-repository-warns.md), and the pod drew the warning of `pinned-image` only, as every image built on the machine does.

| What ran | Result |
| --- | --- |
| The start of 23:05:00 UTC by the CronJob, the one start of the schedule that the hour held | The Job, the pod and the container had the second 23:05:00. The pod waited 1.0 second for its first connection to PostgreSQL and wrote the run of slot 23:05:00 at 23:05:01.7. It deleted 3,047,000 rows in 71.5 seconds and ended as `DONE` with no slot passed over |
| A Job made from the CronJob over 200,000 rows older than 30 days | Deleted in 0.84 seconds, 2 seconds after the pod was made. 1,002 younger rows stayed |
| Memory of the pod, read from `memory.peak` of its cgroup | 5.5 MiB at most, of the limit of 64 MiB |
| Connections of the pod to PostgreSQL during the run of 23:05 | One |
| Two more Jobs in a slot that had its run | Both ended with exit 0 and deleted nothing. The slot kept one run |
| A Job while the job was paused | Deleted nothing and wrote no run |
| A Job after Run now of the Scheduled jobs page | One run, started by staff, with the change that asked for it |
| `kubectl delete pod` during a run, twice | `STOPPED` with the lease cleared, after 1,000 and after 153,000 rows. A later run deleted the rest |
| `kill -9` of the process during a run | The pod and the Job failed, the run stayed open with its lease. A Job made 4 seconds later deleted nothing. A Job made after the lease ended took the same run, deleted the 4,586,000 rows that were left in 152 seconds and ended it as `DONE` |
| The Deployment of money-query-service | `SCHEDULED_JOBS_HERE` was `false` and its metrics named the two other workers only |
| A pod with the labels of the CronJob pod | Reached PostgreSQL and the collector. money-service, membership-service, money-query-service and Kafka did not answer it. The pod mounts no token of the API |

Not measured: 48 slots in a row without a missed or a second run. The hour held one start of the schedule, and the start of 22:05 came before the cluster was up. No run was missed or doubled in what ran. What the deletion costs the requests beside it was not measured.

Right after six million rows were inserted in one transaction, a batch of 1,000 took 2.5 seconds instead of 2 milliseconds: the statistics of `outlast_inbox` were older than the rows, and PostgreSQL sorted all of them for each batch until autovacuum analyzed the table a minute later. A table that grows by its usual traffic does not get there, a bulk load does.

The tests of the service cover the slot, the pause, the lease, the cut and the signal against a real PostgreSQL.

### While two releases run

- **From 0.22.0 to 0.23.0**: a pod of 0.22.0 deletes on its own timer without a lease, beside the CronJob. Both delete the same old rows with `SKIP LOCKED`, and a row is deleted once. A pod of 0.22.0 does not know a pause.
- **Back to 0.22.0**: the chart of 0.22.0 has no CronJob, so the sync removes it, and the pods of 0.22.0 delete as they did. The three tables stay and nothing of 0.22.0 reads them. An open run stays open until 0.23.0 runs again and takes it.

## When to decide again

After the run on the local cluster, when it shows a missed slot or a start that costs more than the deletion. Before a second job becomes a CronJob, and before any job that moves money does: such a job needs an alert for a run that did not happen, which this one does not have. When Compose can start a job on a schedule, the setting goes.

## Links

- [#1038](https://github.com/chrysaor/jaypay-rs/issues/1038)
- [0260](0260-a-scheduled-job-starts-once-in-a-slot-and-a-pause-ends-its-open-run-incomplete.md), [0267](0267-the-checks-against-the-ledger-run-in-a-process-of-their-own.md), [0022](archive/0.11.0/0022-ended-sagas-and-handled-messages-are-kept-30-days.md)
- [runbooks/scheduled-jobs.md](../runbooks/scheduled-jobs.md#the-deletion-of-money-query-service)
