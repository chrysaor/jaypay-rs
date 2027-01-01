# 0336. One setting says which process pays the merchants until it was measured

## Release

0.24.0 (unreleased)

## Status

accepted

## Context

`pay-merchants-by-batch` runs in every instance of payment-service, beside the requests of the customers. It shares their memory limit of 64 MiB, their pool of ten connections, their restarts and their rollouts. payment-service has a second process already, started with the command `jobs`, which runs the check against the ledger, [0267](archive/0.23.0/0267-the-checks-against-the-ledger-run-in-a-process-of-their-own.md). Settlement is a boundary of its own inside the service, [0334](0334-each-table-of-payment-service-has-one-boundary-that-writes-it-and-a-test-reads-the-sql.md), and its use cases need no address of the members and no key of the webhooks.

Nobody has measured whether a run of the payouts harms the requests. The next measurement on AWS compares three states under the same load: the job paused, the job in the service, and the job in `payment-service-jobs`. It needs both places in one build.

## Options

- Move the job to `payment-service-jobs` for good, as 0267 did with the checks. The process that pays needs the address of the bank and Kafka, and the gain is not known.
- Leave it in the service. The third state of the measurement cannot be run.
- A Kubernetes CronJob. 0267 gives the reason against it: a run that outlives its slot and a pause need the lease again.
- A setting for the place, with the place of today as its default.

## Decision

`PAYMENT_PAYOUTS_RUN_IN` is `service` or `jobs`, and `service` when it is not set. Both processes of payment-service read it, and neither starts when it holds anything else.

| | `service` | `jobs` |
| --- | --- | --- |
| payment-service | Looks for the job every 10 seconds, as before | Does not look for it |
| `payment-service-jobs` | The check only, with the settings it had | The check, and looks for the job every 10 seconds |
| Settings `payment-service-jobs` reads | `DATABASE_*`, `SERVICE_MONEY_URL` | The same, `SERVICE_BANKING_URL`, `KAFKA_BOOTSTRAP_SERVERS` and `BUSINESS_TIME_ZONE` |

- The routes of the job stay with the service in both places. A pause, a resume and a request to run reach the process of the jobs as rows of `scheduled_job`.
- The process of the jobs refuses a database whose payout stops were not handed over, as the service does, when it is to pay.
- `jaypay_settlement_payouts_stopped` is served by the process that pays and by no other. Nothing stores it, so the service would serve the 0 of its start and `SettlementPayoutsStopped` would stay silent during a stop. That process reads the control of money-service for it every 30 seconds beside its runs, so a stop and its lift are served while the job is paused. A read that fails there changes nothing, and a run that cannot read the control still says that the payouts are stopped.
- The unpaid payments, the payout authority and the reconciliation of each merchant are in the database. The service serves their gauges in both places and reads them again every 30 seconds. Before, an instance knew the result of a reconciliation only when it had run it itself, and a run of the payouts reconciles every merchant before it pays.
- The rules, the SQL and the lease of a run do not change.

The setting is temporary. Once the three states are measured, the owner picks the place, and the change that carries out the choice deletes the other place, `PAYMENT_PAYOUTS_RUN_IN` and its tests.

## Two executors

Both places can look at once, during a rollout or when the two processes are set differently. The slot and the lease in `scheduled_job_run` let one of them hold a run. The lease does not stop a process that slept past it and wakes, so the tests put one to sleep in a run, end its lease, let the other finish and wake the first. In the tests with money-service and in those with a stand-in there is one batch, one transfer and each payment in it once.

| The first executor slept | What it sent again after it woke |
| --- | --- |
| After it quoted the payouts | Nothing, because the look at its lease was due and showed that it was gone. Such a look is due every 5 seconds |
| After such a look, before it recorded the payouts | The payouts and the request for the batch. The ledger answered with what it had |
| Before it asked for the batch | The request for the batch. The ledger answered with the batch of the day |
| Before it asked the bank | The same batch under the same id. banking-service keeps one attempt for a batch, [0291](archive/0.23.0/0291-a-merchant-is-paid-once-a-banking-day-by-one-transfer-for-many-payments.md) |

So a neighbour can be asked twice after a lost lease, and the id of the batch is what makes it one payout.

## What we gave up

- Two places for one job, a setting to explain and tests for both until the measurement.
- With `jobs`, a day without `payment-service-jobs` pays no merchant. `ServiceDown` tells after two minutes.
- When the service is set to `jobs` and the process of the jobs is not, nobody looks. The job reads `OVERDUE`, and `PaidPaymentNotPaidOut` fires an hour after the payouts were due. Nothing compares the two settings at the start.
- Neither Compose nor a chart sets the variable yet, so `jobs` is not deployed anywhere. `make verify` requires the same variables in Compose and in `deploy/envs/local`, so both get them in one change.

Not measured: the memory of the process of the jobs while it pays, and whether its two connections are enough for a large day. A test pays a day with two connections beside the check.

## When to decide again

When the three states were measured on AWS, or when 0.25.0 is prepared and they were not.

## Links

- [#483](https://github.com/chrysaor/jaypay-rs/issues/483)
- `backend/services/payment-service/tests/payouts_run_apart.rs` and `tests/start_of_the_jobs.rs`
- [Runbook](../runbooks/scheduled-jobs.md#where-the-payouts-run)
