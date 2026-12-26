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
- **The checks.** `scripts/verify/scheduled_jobs.py` reads the period and the offset from `FORGET_EVERY` and `FORGET_AFTER_THE_HOUR` of `backend/services/money-query-service/src/lib.rs` and fails `make verify` when the schedule of a rendered CronJob is another minute or not hourly, when the time zone is not UTC, when two pods may run at once, when the pod has a token of the Kubernetes API, when the image is not that of the service, when the service starts the job too, when the service leaves the job to a CronJob that is not rendered, and when the service of Compose does not start it. The count of the connections takes a CronJob as one connection, and the network policies give its pod PostgreSQL and the collector and nothing else.

The clock of the cluster only wakes the pod. Whether a run starts is decided on the clock of the database, as for every scheduled job.

## What we gave up

One setting that exists for the place without a CronJob. It is the kind of switch [0267](0267-the-checks-against-the-ledger-run-in-a-process-of-their-own.md) refused for the checks. Here the other ways cost a container or leave Compose without the deletion.

A CronJob looks once an hour and a service once a minute. In a cluster a run that staff asked for starts at the next wake of the CronJob, up to an hour later, and a pause ends an open run at its next batch but a paused slot is simply not run. A run that was cut is taken up an hour later, and the slot of that wake gets no run.

When the clock of the cluster is ahead of the clock of the database by more than the start of the pod takes, the pod of :05 finds that the slot has not begun and ends without a run. The five minutes after the hour do not help here, because the slot itself begins at :05. The next wake records the slot in `slots_passed_over`.

Nothing scrapes the pod of the CronJob, and no alert fires for a Job that failed or for a deletion that did not run. The page shows the last change, an open run that does not move as `STALLED`, and the table holds every run with its result. A deletion that is late costs rows of `outlast_inbox` and no total.

`scheduled_job_run` is a second way to record runs beside the tables of the passes of the three checks. It is for a job that has no record of its own, and the checks do not use it.

Not measured before the merge: that Kyverno admits the pod, how long it takes to start, its memory, and 48 slots without a missed or a second run on the local cluster. The tests of the service cover the slot, the pause, the lease, the cut and the signal against a real PostgreSQL.

### While two releases run

- **From 0.22.0 to 0.23.0**: a pod of 0.22.0 deletes on its own timer without a lease, beside the CronJob. Both delete the same old rows with `SKIP LOCKED`, and a row is deleted once. A pod of 0.22.0 does not know a pause.
- **Back to 0.22.0**: the chart of 0.22.0 has no CronJob, so the sync removes it, and the pods of 0.22.0 delete as they did. The three tables stay and nothing of 0.22.0 reads them. An open run stays open until 0.23.0 runs again and takes it.

## When to decide again

After the run on the local cluster, when it shows a missed slot or a start that costs more than the deletion. Before a second job becomes a CronJob, and before any job that moves money does: such a job needs an alert for a run that did not happen, which this one does not have. When Compose can start a job on a schedule, the setting goes.

## Links

- [#1038](https://github.com/chrysaor/jaypay-rs/issues/1038)
- [0260](0260-a-scheduled-job-starts-once-in-a-slot-and-a-pause-ends-its-open-run-incomplete.md), [0267](0267-the-checks-against-the-ledger-run-in-a-process-of-their-own.md), [0022](archive/0.11.0/0022-ended-sagas-and-handled-messages-are-kept-30-days.md)
- [runbooks/scheduled-jobs.md](../runbooks/scheduled-jobs.md#the-deletion-of-money-query-service)
