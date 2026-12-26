# Pause, resume or run a check

Three checks run as scheduled jobs that staff can pause: `check-top-ups-against-the-ledger` of wallet-service, every hour from the full hour, `check-remittances-against-the-ledger` of remittance-service, every hour from a quarter past, and `check-payments-against-the-ledger` of payment-service, every hour from half past, decision [0260](../decisions/0260-a-scheduled-job-starts-once-in-a-slot-and-a-pause-ends-its-open-run-incomplete.md). The paths below are those of wallet-service. Those of remittance-service begin with `/remittance` and those of payment-service with `/payment`, and they go through `/api/remittance` and `/api/payment` of the admin listener of the gateway. The Scheduled jobs page of the admin console reads and sends them: it shows each state below in words, a viewer gets no button, an operator Resume and Run now, and an admin Pause as well. It keeps the `requestKey` of a request whose answer was lost and sends the same request again on the next press, see [limitations](../limitations.md). The Top-up ledger check, the Remittance ledger check and the Payment ledger check pages say of a pass that a pause stopped it, and which pass a staff member asked for.

## Read what a job does

`GET /wallet/jobs` answers each job with `states`, and [`GET /wallet/jobs/{name}`](../api-contract.md#get-walletjobsname) one of them. `readAt` is the clock of the database the states were computed at.

| `states` holds | Meaning | What to do |
| --- | --- | --- |
| `IDLE` | No pass is open and none is asked for. `nextSlotAt` is when the next slot begins, and the first look after it starts a pass | Nothing |
| `RUN_ASKED` | A staff member asked for a pass, `runAsked`. The next look, a minute later at most, starts it | Nothing |
| `RUNNING` | An instance holds the lease of the open pass, `openRun.leasedBy` until `openRun.leasedUntil` | Nothing |
| `WAITING` | A pass is open and no instance holds its lease now, as between two turns | Nothing |
| `STALLED` | The same, and the pass did not move for 600 seconds. A pass that waits for the ledger or for a walk that is held back reads the same | Read the newest pass in `GET /wallet/ledger-passes` and the log of the worker of the check. Nothing acts on the word |
| `PAUSED` | No pass starts until `paused.pausedUntil`. `paused` is the change with the staff member and the reason | Resume when the reason is over, or wait for the end |
| `STOPPING` | A pause asked the open pass to stop. It ends `INCOMPLETE` at its next step, or a minute after its lease ran out when its instance died | Nothing. It stays while the pass is open, also after a resume |

`PAUSED` stands beside the state of the open pass, as in `PAUSED` and `STOPPING`.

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

Each check runs in its service: every instance of the service looks once a minute, and the lease of a pass lets one of them go on with it. `SCHEDULED_JOBS` is `here` unless set. A value other than `here` and `apart` stops the start.

The same image can run the checks apart, which no environment does yet, decision [0267](../decisions/0267-where-the-checks-run-waits-for-a-measurement.md). Started with the command `jobs`, as in `wallet-service jobs`, a service applies its migrations, starts its check and nothing else, answers `/health` and `/metrics` on port 9080 and does not listen on 8080. A service with `SCHEDULED_JOBS=apart` starts no check and still answers the routes of the job, the passes and the findings, and still serves the gauges of the check, which it reads from the database. When the service runs with `apart` and nothing runs `jobs`, no pass starts and none goes on, and the alert that the check did not run, as `WalletTopUpsNotCheckedAgainstTheLedger`, fires after its time.

## What this does not do

- It does not end a pass at once. A step that already asked the ledger ends first.
- It does not pause the sweeps, the payouts or any worker but the three checks.
- It does not make up the hours of a pause: the first pass after it reads from where the last one stopped.
- The service does not check the role. A request that reaches it past the gateway with a staff name is taken, so the network policy and the gateway are the control.
