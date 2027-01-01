# 0260. A scheduled job starts once in a slot, and a pause ends its open run incomplete

## Release

0.23.0

## Status

accepted

## Context

Two checks run on a timer in every instance: the pass of wallet-service over its top-ups and the ledger, [0257](0257-a-pass-over-the-top-ups-reads-the-new-entries-the-listed-top-ups-and-the-open-findings.md), and the pass of payment-service over its payments. A third, the check of the remittances of remittance-service, is planned, with a start at a quarter past each hour. Each kept its own rule for when a pass starts, and nobody could stop one, start one or see why none ran. The owner asked for one contract for jobs that run on a schedule, with a pause, a resume and a run that staff ask for, kept in the database of the service and without a scheduler outside it.

A pass already is a kept run with a lease, a place and a result. Several instances run it, and an instance of 0.22.0 may hold it during a rollout and after a rollback.

The start of a pass was one statement that read `now()` and the start of the pass before. Two instances could not start two, because one index allows one open pass. A statement that waits for a lock judges with a time it read before the wait.

## Options

For where the run of a job is kept:

- A table of runs for all jobs, with a lease of its own, beside the pass. A pass would have two leases, and a run could end while its pass goes on.
- The pass is the run. The job adds a row that controls it and three columns to the pass.

For when a run starts:

- A fixed time after the start of the one before, as until now. Each start is later than planned by the time of a look, so the starts drift, and a run staff asked for moves every start after it.
- Slots of the clock of the database: a slot is `period` long and starts at `offset` past a multiple of it. One run starts in a slot, at the first look in it.

For what a pause does to the open run:

- Let it end by itself. A pause before a restore of the ledger would not stop the questions to the ledger for up to an hour.
- Delete or reset it. A row of the record is lost.
- Ask it to stop, on its own row. The instance that holds it ends it at its next step.

For what such a pass tells:

- The result its counts give. A pass stopped after a whole walk and before its comparison would be `PASS` without a comparison.
- `INCOMPLETE`, always.

## Decision

`jaypay_common::jobs` holds the contract. A job has a name and a schedule, `Every { period, offset }`, and implements `Job`: `standing`, `begin`, `ask_to_stop`, `turn` and `open_run`. Each service that runs a job has the tables `scheduled_job`, one row for a job, and `scheduled_job_change`, one row for an action of staff.

A look is one transaction. It locks the row of the job, reads `clock_timestamp()` in a statement after the lock, asks the job for its standing and decides:

| The job | The look |
| --- | --- |
| Is paused until a later time | Asks the open run to stop. Starts none |
| Has an open run | Starts none |
| Was asked to run | Starts a run `STAFF` that names the change, and empties the request |
| Started no run in the slot of this time | Starts a run `TIMER` |
| Started one in this slot | Rests |

The run gets the time of the look as its start, so the start is never before the lock was held. After the look the instance takes a turn of the job when a run is open. A step of a run does not lock the row of the job, so a look waits for no step.

`pause`, `resume` and `run_now` lock the same row. Each keeps a change with the staff member, the reason and a key of the request. The same key with the same request answers the change that was kept, and with another request it is refused. A pause ends at a time of at most seven days later and then is over without a resume. It withdraws a run that was asked for and names it in `withdrew_change`. A resume does not take up a run that was asked to stop. A run is not asked for while the job is paused or a run is open, and a second request before the look answers the first.

The check of the top-ups is the first job, `check-top-ups-against-the-ledger`, every hour from the full hour. `top_up_ledger_pass` gets `started_by`, `asked_by_change` and `stop_asked_by_change`. The statement that leases, moves or reads the pass tells the step that a stop was asked. Such a step asks the ledger nothing and ends the pass. The statement that ends a pass writes `walk_verified` false and `INCOMPLETE` when `stop_asked_by_change` is set, whatever the pass read. It moves neither the place of the walk nor the lap, and the list keeps what was not compared, so the next pass reads it.

The gauges of the check are read by a worker of their own, `watch-the-check-against-the-ledger`, as in payment-service, because a paused job takes no turn.

The check of the payments is the second job, `check-payments-against-the-ledger`, every hour from half past, so the two checks do not ask the ledger at the same minute. `payment_ledger_pass` gets the same three columns. The time of the look is the start of the pass. The pass judges with that time whether the ceiling before waited long enough, and a ceiling it reads anew gets the clock of the statement that read it, so the wait of 6 minutes never begins before the ids were read. A step that was told of the stop asks the ledger nothing and ends the pass with `gave_up`, and the statement that ends a pass writes `gave_up` and `INCOMPLETE` when `stop_asked_by_change` is set, whatever the pass read. The checks of the table want `gave_up` on a pass that ends before the last payment and the last refund of its range, and no reader of `gave_up` decides anything about money by it. The next pass goes on from `compared_to`, `refund_compared_to`, the place of the walk and the lap, which a stop does not move. A step whose question about one payment, one refund or one entry failed, or whose page of the walk failed for the last time it is halved, reads the request to stop again before it asks whether the ledger answers at all, so a pause is followed by one question at most also there. That read makes the longest step 102 seconds, and the lease of a pass is three times the longest step, so it grows from 5 to 6 minutes. An instance of 0.22.0 keeps its 5 minutes, which only tells when another instance may take the pass.

The routes and the page follow in their own changes. The decision about workers in pods of their own and about a CronJob is not made here.

## What we gave up

A pass no longer starts an hour after the one before. After the release the first pass may start up to an hour early, at the next full hour. A pass that runs past the end of its slot is followed by one at the next look, and one that runs past two slots is followed by one, not two: a slot without a start is not made up.

A step that already asked the ledger when the pause was kept ends its transaction. The pass asks the ledger at most that one time after the pause.

An instance of 0.22.0 does not know the request. It starts a pass while the job is paused, and it ends a pass that was asked to stop by its own rules, which may be `PASS`. The row keeps `stop_asked_by_change`, so the record tells that it happened. A CHECK that refuses it would fail the statement of 0.22.0 on the schema of 0.23.0. An instance of 0.23.0 asks a pass that 0.22.0 started during a pause to stop at its next look and ends it when its lease is free.

A request to run that finds another one waiting is answered with that one and is not kept under its own key. Sent again after that run began and ended, it asks for one more run, which reads and changes no money.

A pause is not checked against the time of the caller, only against the clock of the database.

`gave_up` of a pass over the payments no longer says only that the ledger was silent for 30 minutes. `GET /payment/ledger-passes` reads `stop_asked_by_change` beside it: `stopped` is a pass that ended `INCOMPLETE` after a pause asked it to stop, and `gaveUp` is true only without that request. The Payment ledger check page of the admin console says each in words of its own.

The routes of a job are the same in every service, `routes` of `jaypay_common::jobs`: the job with its states, its changes, and `pause`, `resume` and `run-now`. A service names no role. The gateway keeps the reads for a viewer, a resume and a run for an operator and a pause for an admin, and the service refuses a request that names no staff member. The states are computed at the read from the row of the job and the open run, which `Job` tells with `open_run`, and are not stored. The runs of a job are not a route of the job: each check lists its passes itself, and the answer got `startedBy`, `askedByChange`, `stopAskedByChange` and `stopped`.

While the check of the payments is paused nothing compares a payment with the ledger, for seven days at most. No payout waits for the check and no finding is cleared by a pause, so the cost is the time until a difference is seen. The alert for two hours without a whole pass fires during a pause and is not silenced by it.

A pass of the payments whose instance died is taken by another one after 6 minutes and no longer after 5, and a pass that was asked to stop while its instance died ends a minute later.

The row of a job is added by a migration. A job that has none makes every look fail, which the log tells.

## When to decide again

When a job needs more than one run at a time, or a slot that a calendar gives and not a period. When 0.22.0 is no longer the oldest release to go back to: the tests beside the statements of 0.22.0 go then, and a CHECK can refuse `walk_verified` on a pass that was asked to stop. When the measurement of workers in pods of their own is done.

## Links

- [#1038](https://github.com/chrysaor/jaypay-rs/issues/1038)
- [0257](0257-a-pass-over-the-top-ups-reads-the-new-entries-the-listed-top-ups-and-the-open-findings.md), [0258](0258-the-old-top-ups-and-the-old-entries-are-read-again-in-a-lap-that-begins-anew-when-the-ledger-went-back.md)
- [States](../../../flow-states.md#check-of-the-top-ups-of-wallet-service-against-the-ledger) of the top-ups and [of the payments](../../../flow-states.md#check-of-the-payments-against-the-ledger)
- [Limits](../../../limitations.md#wallet-service) of wallet-service and [of payment-service](../../../limitations.md#payment-service)
