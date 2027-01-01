# Pause, resume or run a check

Three checks run as scheduled jobs that staff can pause: `check-top-ups-against-the-ledger` of wallet-service, every hour from the full hour, `check-remittances-against-the-ledger` of remittance-service, every hour from a quarter past, and `check-payments-against-the-ledger` of payment-service, every hour from half past, decision [0260](../decisions/archive/0.23.0/0260-a-scheduled-job-starts-once-in-a-slot-and-a-pause-ends-its-open-run-incomplete.md). The paths below are those of wallet-service. Those of remittance-service begin with `/remittance` and those of payment-service with `/payment`, and they go through `/api/remittance` and `/api/payment` of the admin listener of the gateway. The Scheduled jobs page of the admin console reads and sends them: it shows each state below in words, a viewer gets no button, an operator Resume and Run now, and an admin Pause as well. It keeps the `requestKey` of a request whose answer was lost and sends the same request again on the next press, see [limitations](../limitations.md). The Top-up ledger check, the Remittance ledger check and the Payment ledger check pages say of a pass that a pause stopped it, and which pass a staff member asked for.

## Read what a job does

`GET /wallet/jobs` answers each job with `states`, and [`GET /wallet/jobs/{name}`](../api-contract.md#get-walletjobsname) one of them. `readAt` is the clock of the database the states were computed at.

| `states` holds | Meaning | What to do |
| --- | --- | --- |
| `IDLE` | No pass is open and none is asked for. `nextSlotAt` is when the next slot begins, and the first look after it starts a pass | Nothing |
| `RUN_ASKED` | A staff member asked for a pass, `runAsked`. The next look, a minute later at most, starts it | Nothing |
| `OVERDUE` | No pass is open, the job is not paused, and no pass started in the slot of now, which began at `overdueSlotAt`, 600 seconds ago or longer. It stands also beside `RUN_ASKED` | Read the log of the worker of the check, or the CronJob and its last Job for [the deletion of money-query-service](#the-deletion-of-money-query-service). Run now asks for a pass of a check at once. Nothing alerts on the word |
| `RUNNING` | An instance holds the lease of the open pass, `openRun.leasedBy` until `openRun.leasedUntil` | Nothing |
| `WAITING` | A pass is open and no instance holds its lease now, as between two turns | Nothing |
| `STALLED` | The same, and the pass did not move for 600 seconds. A pass that waits for the ledger or for a walk that is held back reads the same | Read the newest pass in `GET /wallet/ledger-passes` and the log of the worker of the check. Nothing acts on the word |
| `PAUSED` | No pass starts until `paused.pausedUntil`. `paused` is the change with the staff member and the reason | Resume when the reason is over, or wait for the end |
| `STOPPING` | A pause asked the open pass to stop. It ends `INCOMPLETE` at its next step, or a minute after its lease ran out when its instance died | Nothing. It stays while the pass is open, also after a resume |

`PAUSED` stands beside the state of the open pass, as in `PAUSED` and `STOPPING`.

`lastRun` is the pass that ended last, with who started it, when it ended, its `result`, whether a pause or the end of its process stopped it, and for a deletion that failed what PostgreSQL said. The page shows it as Last pass that ended, with how long it took. It stays while the next pass is open.

`OVERDUE` is computed when the job is read and stored nowhere. It waits 600 seconds, the `startingDeadlineSeconds` of the CronJob, or half the period of the job when that is less: 300 seconds for the job of every 10 minutes. A job that never ran is not overdue. A slot in which a pause ended or a pass ended is not overdue either: the start of that slot may have found the pause or the open pass and gone away, and a CronJob does not come back before the next hour. Such a slot without a pass shows as overdue ten minutes into the slot after it.

## Pause

Pause a check before the ledger is restored or taken down on purpose, so that it asks the ledger nothing meanwhile. Only an admin may, and not before every instance runs 0.23.0, see [limitations](../limitations.md).

1. Send `POST /wallet/jobs/check-top-ups-against-the-ledger/pause` with `until`, at most seven days from now, `reasonCode`, `reason`, `reference` and a new `requestKey`. Send the same body again when the answer was lost: the same key answers the change that was kept.
2. The answer holds the change and the job. `states` holds `PAUSED`, and `STOPPING` when a pass was open. A run that was asked for and had not begun is withdrawn, and `change.withdrewChange` names it.
3. Read `GET /wallet/jobs/{name}` a minute later. Without `STOPPING` the pass has ended, as `stopped` in `GET /wallet/ledger-passes`, after one more question to the ledger at most.
4. 400 `PAUSE_TOO_LONG` says that `until` is not after the clock of the database or more than seven days later. A longer stop is a second pause before the first ends, with a new key: **Change the end** on the Scheduled jobs page. Do not resume in between, because a pass can start then.

A pause holds no payout and no top-up back and clears no finding. `WalletTopUpsNotCheckedAgainstTheLedger`, `RemittancesNotCheckedAgainstTheLedger` and `PaymentsNotCheckedAgainstTheLedger` fire two hours into a pause and are not silenced by it, so name the pause in the incident.

## Resume and run

1. Send `POST /wallet/jobs/{name}/resume` with a reason and a new `requestKey`. An operator may. 409 `JOB_NOT_PAUSED` says that no pause is in force, also when its end has passed.
2. A resume starts nothing. The first look in a slot in which no pass started starts one. A pass the pause stopped is not taken up again, also when the resume came within the minute, and the hour it was started in gets no second pass by the timer.
3. To compare now, send `POST /wallet/jobs/{name}/run-now` with a reason and a new `requestKey`. 409 `JOB_RUNNING` says that a pass is open, the stopped one until it ended: ask again a minute later. 409 `JOB_PAUSED` says that the pause is still in force. A second request before the pass began answers the first.
4. Read `GET /wallet/ledger-passes`. The pass has `startedBy` `STAFF` and `askedByChange`, and it goes on from where the stopped pass got to.

## Who did what

`GET /wallet/jobs/{name}/changes` lists every pause, resume and request to run, newest first, with the staff member, the reason code, the reason, the reference and the key. The rows are in `scheduled_job_change` of the database of the service and are never changed.

## Where the checks run

Each check runs in a process of its own beside its service, decision [0267](../decisions/archive/0.23.0/0267-the-checks-against-the-ledger-run-in-a-process-of-their-own.md): `wallet-service-jobs`, `remittance-service-jobs` and `payment-service-jobs`, a Deployment in `local`, `dev` and `prod` and a container in Compose. It is the image of the service started with the command `jobs`, as in `wallet-service jobs`. It applies the migrations of the service, starts the check and nothing else, answers `/health` and `/metrics` on port 9080 and does not listen on 8080. It looks once a minute, and `openRun.leasedBy` names its pod while it holds a pass. While a rollout runs two of them, the lease of the pass lets one go on with it.

The service starts no check. It answers every request of this page, also while the process of the jobs is down, and serves the gauges of the check, which it reads from the database. The process of the jobs reads a pause, a resume and a request to run from `scheduled_job` at its next look.

| What you see | What it means | What to do |
| --- | --- | --- |
| `ServiceDown` with `service` `wallet-service-jobs`, `remittance-service-jobs` or `payment-service-jobs` | Prometheus has not reached the process for two minutes. No pass starts and the open one does not go on. The requests of the customers are not touched | Read `kubectl -n <environment> get deployment,pods -l app.kubernetes.io/name=<service>-jobs` and the log of the pod. It needs PostgreSQL to start and money-service to compare |
| `WalletTopUpsNotCheckedAgainstTheLedger`, `RemittancesNotCheckedAgainstTheLedger` or `PaymentsNotCheckedAgainstTheLedger` without `ServiceDown` | The process runs and no pass ended `PASS` or `MISMATCH` for two hours | Read `GET /wallet/jobs` for a pause and `GET /wallet/ledger-passes` for where the passes stopped |
| `STALLED` in `GET /wallet/jobs` | The open pass has no holder and did not move for 600 seconds | The same as for `ServiceDown` when no pod of the jobs is ready |

Keep `jobs.replicas` at 1. A second pod of one does not fit the connections of PostgreSQL, see [system-reference](../system-reference.md#what-every-service-shares), and `make verify` refuses it.

### While two releases run

- **From 0.22.0 to 0.23.0**: one sync adds the three Deployments and replaces the pods of the services. A pod of 0.22.0 still checks the top-ups or the payments itself, beside the new process, and the lease keeps one pass open at a time. [Limitations](../limitations.md) say what a pod of 0.22.0 does not know. From the end of the last pod of 0.22.0 until the process of the jobs is ready nobody looks, so a pass begins or goes on that much later.
- **Back to 0.22.0**: the chart of 0.22.0 has no such Deployment, so the sync removes the three, and the pods of 0.22.0 check the top-ups and the payments as they did. 0.22.0 has no check of the remittances. A process of the jobs that is still there beside pods of 0.22.0 is one more instance of 0.23.0 under the same lease.
- **Between two builds of 0.23.0**: a pod of a build that ran the check inside the service and the process of the jobs begin one pass in a slot and end it once.

## The deletion of money-query-service

`forget-handled-recharges` of money-query-service is a scheduled job too, decision [0268](../decisions/archive/0.23.0/0268-one-scheduled-job-is-started-by-a-cronjob-and-a-service-without-one-starts-it-itself.md). Every hour from five minutes past it deletes the records of `outlast_inbox` that are older than 30 days, in batches of 1,000. Its paths begin with `/money/query` and go through `/api/money-query` of the admin listener, and the Scheduled jobs page shows it under money-query-service. The states, the pause, the resume and the request to run are those above, with these differences.

- **Who starts it.** In `local`, `dev` and `prod` the CronJob `money-query-service-forget-handled-recharges` starts a pod at minute 5 of every hour, UTC. The pod applies the migrations, looks once with one connection and ends. The service starts nothing there, `SCHEDULED_JOBS_HERE` `false`. In Compose the service looks once a minute, `SCHEDULED_JOBS_HERE` `true`.
- **A run that staff ask for** starts at the next look: within a minute in Compose, at the next wake of the CronJob in a cluster. To run it at once in a cluster, ask for the run and then start a pod: `kubectl -n <environment> create job --from=cronjob/money-query-service-forget-handled-recharges forget-now-$(date +%s)`. A pod that was started without a request finds that the slot has its run and deletes nothing. The CronJob owns a Job made this way: it writes the event `UnexpectedJob` for it and removes it with the next one, because it keeps one Job that succeeded and one that failed, so read the log before the next start.
- **A pause** costs rows and nothing else: the records stay past their 30 days, and no total changes. No alert fires during it.
- **The passes** are the rows of `scheduled_job_run` in the database `money_query`: `SELECT run_id, slot_start, started_by, started_at, done, result, failure, slots_passed_over, ended_at FROM scheduled_job_run ORDER BY run_id DESC LIMIT 24`. `done` is the number of records deleted. No page lists them.

| What you see | What it means | What to do |
| --- | --- | --- |
| A run with `result` `STOPPED` | A pause stopped it, or its pod got SIGTERM, as at the drain of a node | Nothing. The run of the next slot deletes the rest |
| A run with `result` `FAILED` | A batch failed, and `failure` holds what PostgreSQL said. The page shows it as the last pass that ended until another ends | Read `failure`. The next slot starts a new run |
| `STALLED`, or `WAITING` for longer than an hour | The pod of the run died and no pod took the run yet | Read `kubectl -n <environment> get cronjob,jobs,pods -l app.kubernetes.io/name=money-query-service-forget-handled-recharges`. The next pod takes the same run. The hour of that pod gets no run of its own, and the run after it counts it in `slots_passed_over` |
| `slots_passed_over` above 0 | That many slots since the run before had no run: a pause, a CronJob that was suspended or late by more than ten minutes, a pod that did not start, or a clock of the cluster ahead of the clock of the database | Read the events of the CronJob. Nothing is run again for a slot: one run deletes all that is old |
| No run for hours and no pause | The CronJob does not start pods, or each pod fails before it looks | The same command, then the log of the last pod. The page shows `OVERDUE` from ten minutes into the slot. Nothing alerts on this |

### While two releases run

- **From 0.22.0 to 0.23.0**: a pod of 0.22.0 deletes on its own timer, beside the CronJob, and does not know a pause. Each old record is deleted once.
- **Back to 0.22.0**: the sync removes the CronJob and the pods of 0.22.0 delete as before. `scheduled_job`, `scheduled_job_change` and `scheduled_job_run` stay, and an open run stays open until 0.23.0 runs again.

## The notices of banking-service

`tell-of-confirmed-bank-accounts` of banking-service is a scheduled job too, decision [0280](../decisions/archive/0.23.0/0280-a-registration-tells-membership-service-and-a-job-tells-again-for-a-day.md). Every 10 minutes it tells membership-service of every member who registered a bank account in the last 24 hours and whose current account is valid, in batches of 100, so that a member whose notice was lost at the registration becomes valid. banking-service starts it itself in every environment and looks every 10 seconds. Its paths begin with `/banking` and go through `/api/banking`, see [`GET /banking/jobs`](../api-contract.md#get-bankingjobs), and the Scheduled jobs page of the admin console reads and sends them. The states, the pause, the resume and the request to run are those above, with these differences.

- **A pause** holds the notices of the job back and no registration: a registration still tells membership-service itself. A member whose notice was lost stays not valid, and is answered 503 `MEMBER_NOT_VALID_YET`, until the job runs again. A pause of more than 24 hours loses the notices of the registrations before it, and such a member registers the account again.
- **The runs** are the rows of `scheduled_job_run` in the database `banking`: `SELECT run_id, slot_start, started_by, started_at, done, result, failure, slots_passed_over, ended_at FROM scheduled_job_run ORDER BY run_id DESC LIMIT 24`. `done` is the number of notices membership-service took, also those of members that were valid already.

| What you see | What it means | What to do |
| --- | --- | --- |
| A run with `result` `FAILED` and `membership-service did not take the notice of N members` | membership-service answered that many notices with something else than 200 or 404. The other members were told | Read the log of membership-service. The run of the next slot tells again |
| A run with `result` `FAILED` and `membership-service did not answer a notice` | A request got no answer, and the run ended there | Read whether membership-service is up. The run of the next slot starts from the first member |
| The warning `membership-service knows no member or no notice of a confirmed bank account` | membership-service answered 404: it runs 0.22.0, or the member is not stored | Nothing while 0.22.0 runs. Afterwards read the member |
| `slots_passed_over` above 0 | That many slots of 10 minutes had no run: a pause, a run that took longer than its slot, or no instance of banking-service | Nothing is run again for a slot: one run tells of the whole day |

## The payments of the payout batches

`post-the-payments-of-batches` of money-service is a scheduled job too, decision [0291](../decisions/archive/0.23.0/0291-a-merchant-is-paid-once-a-banking-day-by-one-transfer-for-many-payments.md). It fills [the draft of a batch](../flow-states.md#the-draft-of-a-batch) and makes the batch, and it confirms, reverses or releases the payments of a batch after the bank decided, see [the work](../flow-states.md#the-work-on-the-payments-of-a-batch). It runs in `money-service-jobs`, looks every 5 seconds and starts a run in a minute that has work. Its paths begin with `/money`. The states, the pause, the resume and the request to run are those above, with these differences.

- **No work, no run.** The timer starts nothing when no draft and no batch waits, and the job is then `IDLE` and never `OVERDUE`. A run that staff ask for still runs and ends `DONE` with `done` 0.
- **A pause** stops the open run after the part it is in, up to 1,000 payments. The money that moved is booked all the same, because the service does that when banking-service tells it. The merchants whose batches wait get no other batch and no first grant. No merchant gets a new batch either: a request for one is taken and answers `MAKING` until the job runs again, and a draft that is not whole when the day ends is dropped. To stop new payouts and let the records of the last ones go on, use the [stop of the payouts](payout-budget-limits.md) and not the pause.
- **The runs** are the rows of `scheduled_job_run` in the database `money`. `done` is the number of payments, those put into a draft or taken out of one as well. What is left is in `payout_batch_work` and `payout_batch_draft`:

```sql
SELECT b.merchant_id, w.batch_id, w.kind, w.payments, b.payments AS of_payments, w.queued_at, w.served_at, w.stopped_because, w.stopped_at_payment
FROM payout_batch_work w JOIN payout_batch b USING (batch_id)
WHERE w.done_at IS NULL ORDER BY w.queued_at;

SELECT merchant_id, batch_id, payout_day, payments, of_payments, queued_at, served_at, dropped_because, stopped_because, stopped_at_payment
FROM payout_batch_draft
WHERE sealed_at IS NULL AND emptied_at IS NULL ORDER BY queued_at;
```

| What you see | What it means | What to do |
| --- | --- | --- |
| A run with `result` `FAILED` and the id of a batch in `failure` | A part of that batch failed and changed nothing. The other batches went on | Nothing the first time: the run of the next minute tries it again. When it repeats, read `failure` and the log of `money-service-jobs` |
| A draft with `dropped_because` | Something changed while it was filled. Its payments are released in parts, and nothing was granted or sent | Nothing. End what the reason names, see [`POST /ledger/payout-batches`](../api-contract.md#post-ledgerpayout-batches) |
| A draft with `stopped_because` | A payment, the count or the sum is not what was recorded when the target was closed. The merchant waits as `DRAFT_STOPPED` | Compare the payment in `stopped_at_payment` with `payout_obligation`, its entries and its row in `ledger_command`. Once the cause is gone, [have it checked again](#check-a-stopped-batch-again). No action drops the draft. Do not change the row by hand |
| Work with `stopped_because` | A payment, or the count and the sum, is not what the batch recorded. The batch is held as `PAYOUTS_DO_NOT_MATCH` | Compare the payment in `stopped_at_payment` with `payout_obligation`, its entries and its row in `ledger_command`. Once the cause is gone, [have it checked again](#check-a-stopped-batch-again) |
| `ServiceDown` with `service` `money-service-jobs` | The process is not there. The evidence is still taken, and no payment follows | As for [the checks](#where-the-checks-run). It needs PostgreSQL with the migrations of its release and no other service |
| A `REVERSAL` that waits beside a stopped `CONFIRMATION` | A reversal begins only after the confirmation of its batch is done | As for the stopped work |

### Check a stopped batch again

1. Open the batch on the Payout batches page, Stuck only lists it. The page names the payment, or says that the sum differs.
2. Find out why that payment is not as recorded and have a developer put the cause right. No action skips a payment.
3. As an operator press Check again and give the reason. [The route](../api-contract.md#post-ledgerpayout-progressbatchesbatchidrecheck) does the same.
4. The job starts from the first payment, a minute later at most, and writes no payment twice. While the job is paused the check waits.
5. Read the result under Checks asked for by staff. `All as recorded` ended the work, and the hold that this stop made. `Stopped again` names a payment that still differs. `Making given up` means that the day passed or something else changed, and the payments go into a later batch.

A hold for what the bank said stays after the check, see [held batches](payouts-by-batch.md#held-batches). Every check stays in `payout_batch_recheck`:

```sql
SELECT recheck_id, kind, staff, reason_code, reason, reference, asked_at, stopped_at, stopped_because, stopped_at_payment, payments
FROM payout_batch_recheck WHERE batch_id = '<batch id>' ORDER BY recheck_id;
```

## The payouts of the merchants

`pay-merchants-by-batch` of payment-service is a scheduled job too, decision [0291](../decisions/archive/0.23.0/0291-a-merchant-is-paid-once-a-banking-day-by-one-transfer-for-many-payments.md). Every 5 minutes it pays the merchants of the day and reads how their batches ended, see [the steps](../flow-states.md#batches-of-the-payouts-in-payment-service). payment-service starts it itself in every environment and looks every 10 seconds, unless [a setting](#where-the-payouts-run) gives it to `payment-service-jobs`. No switch of payment-service turns it off since 0.23.0, decision [0323](../decisions/archive/0.23.0/0323-the-sender-of-one-payout-for-each-payment-is-deleted.md).

- **Read, pause and start it** with `/payment/jobs/pay-merchants-by-batch` or on the Scheduled jobs page, as the checks. While the job is paused no merchant is paid and no payment of a moved batch is settled, and what is at the bank already goes on. A pause has no alert. The [Payout batches page](payouts-by-batch.md#why-a-merchant-waits) shows how far each batch is and why a merchant waits. A [stop of the payouts](../flow-states.md#blocks-of-the-payouts) keeps it from sending.
- **The runs** are the rows of `scheduled_job_run` in the database `payment`: `SELECT run_id, slot_start, started_at, moved_at, leased_by, done, result, failure, slots_passed_over, ended_at FROM scheduled_job_run WHERE job_name = 'pay-merchants-by-batch' ORDER BY run_id DESC LIMIT 24`. `done` is the number of payouts the ledger recorded. It grows while the run goes on.

| What you see | What it means | What to do |
| --- | --- | --- |
| `result` `FAILED` | `failure` is the outcome of the run, such as `LEDGER_NOT_RECONCILED` or `HOLIDAYS_NOT_LISTED`, see [the outcomes](../observability.md) | Mend the cause. The next run goes on from the rows |
| `leased_by` is set and `leased_until` is over | The instance died in the run | Nothing. The next look of any instance takes the same run |
| `slots_passed_over` above 0 | A run took longer than its slot, as with a merchant of many payments, or no instance ran | Nothing is run again for a slot |
| The run is `DONE` and a merchant was not paid | It waits | Read [why](payouts-by-batch.md#why-a-merchant-waits) |

### Where the payouts run

`PAYMENT_PAYOUTS_RUN_IN` says which process of payment-service looks for the job, decision [0336](../decisions/0336-one-setting-says-which-process-pays-the-merchants-until-it-was-measured.md). It is there to measure both places and goes with the one that is not chosen.

| Value | Who pays | What `payment-service-jobs` needs |
| --- | --- | --- |
| `service`, also when it is not set | Each instance of payment-service | Nothing more than for the check |
| `jobs` | `payment-service-jobs` | `SERVICE_BANKING_URL`, `KAFKA_BOOTSTRAP_SERVERS` and `BUSINESS_TIME_ZONE`, as payment-service has them, and the way to banking-service and Kafka |

- **Set it on both processes in one change.** Each reads it at its start and ends with an error that names the variable when the value is another word. During the rollout both may look, and the lease lets one of them hold a run.
- **The requests stay where they are.** payment-service answers the state, the pause, the resume and the request to run in both places.
- **The alert of a stop** comes from the process that pays: with `jobs`, `SettlementPayoutsStopped` names an instance of `payment-service-jobs`.
- **To go back**, set `service` on both. A run that was open is taken over when its lease ends, 6 minutes later at most.

| What you see | What it means | What to do |
| --- | --- | --- |
| `OVERDUE` on the job, and no pod looks | payment-service is set to `jobs` and `payment-service-jobs` is not, or is not there | Compare the variable on both, then read the pod as for [the checks](#where-the-checks-run) |
| `ServiceDown` with `service` `payment-service-jobs` while the payouts run there | No merchant is paid and no check runs. What is at the bank goes on | As for the checks. It needs banking-service and Kafka for the payouts, and starts without them |

## What this does not do

- It does not end a pass at once. A step that already asked the ledger ends first.
- It does not pause the sweeps, or any worker but the three checks, the deletion of money-query-service, the notices of banking-service, the payments of the payout batches and the payouts of the merchants by batch.
- It does not make up the hours of a pause: the first pass after it reads from where the last one stopped.
- The service does not check the role. A request that reaches it past the gateway with a staff name is taken, so the network policy and the gateway are the control.
