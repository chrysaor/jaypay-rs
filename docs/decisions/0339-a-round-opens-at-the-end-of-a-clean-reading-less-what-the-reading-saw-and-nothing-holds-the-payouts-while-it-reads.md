# 0339. A round opens at the end of a clean reading, less what the reading saw, and nothing holds the payouts while it reads

## Release

0.24.0 (unreleased)

## Status

accepted. This record and the model are the first change of [#1262](https://github.com/chrysaor/jaypay-rs/issues/1262). The section "What follows" says which change of that issue brought which part. The last one, the schedule of 30 minutes, is in the code since 2027-01-02. The time limit of a reading, 8 and 25 seconds, is as it was and waits for the size of the ledger the owner aims at.

## Context

money-service reads the whole ledger every 60 seconds, decision [0163](archive/0.21.0/0163-a-reconciliation-of-the-ledger-is-a-kept-run-that-one-instance-claims-for-each-minute.md). Where the limits of the payouts are approved, that reading is a deciding run of [0206](archive/0.22.0/0206-recover-a-prepared-payout-without-repeating-permission-to-send.md): it writes itself into `payout_control.deciding_run_id` when it starts, the gate refuses every new payout entry and every first grant while that column is set, and a clean pass empties the amount of the round and clears the column. A reading that fails, finds a mismatch or dies keeps the column set. Only another deciding run takes it over, as [0272](archive/0.23.0/0272-an-open-reservation-is-granted-again-and-a-key-is-sent-only-while-the-bank-has-no-record-of-it.md) decided, and the hold of a run that ended without a pass has no run that may take it over. #1262 is that state: with limits approved, one failed reading stops every payout and nothing in the service ends the stop.

The owner asked on 2027-01-02 for the ledger to be read just before money is sent and every 30 minutes, and not every minute. A payout then depends on a reading that it asks for itself, so a rule in which a reading can close the payouts for good becomes the first thing a payout meets.

What the hold protects was read from the code before the design. The amount of a round, `payout_usage.round_amount`, is what the ledger may permit after the last reading that was clean, and it bounds what is paid between a mismatch and the reading that finds it, invariant I4 of [0172](archive/0.21.0/0172-money-service-permits-a-payout-twice-and-a-payout-the-bank-did-not-answer-for-is-not-sent-again.md). A reading takes its snapshot when it starts and ends seconds later. A grant that commits between the two is not in the snapshot, and a reading that emptied the round at its end would forget it: up to one limit before the end and one more after it. The hold prevents that by refusing every grant in between. That is the one thing it protects in money, and the claim this record rests on.

## Options

| | What | What it keeps and costs |
|---|---|---|
| A | Keep the hold and let the next clean reading take over the hold of a run that failed or found a mismatch. | The smallest change. The three columns, the taking over, the readings that only observe and the publication after a restart all stay, with one rule more. Every payout still waits while the ledger is read. |
| B | Remove the hold. The end of a clean reading opens the round with the amount of the round now, less the amount the reading saw in its snapshot. The gap of evidence and the block for a run past its deadline go too. | Three states that close the payouts, one cause of a block and two alerts are gone, and no state is left that a failed reading has to be rescued from. One column is added. 0206, 0172 and 0174 are changed in part. |
| C | B without the subtraction: the round opens empty. | No new column. Two limits can be permitted after one clean snapshot, so every limit would have to be approved at half of what is meant. |
| D | No age of a proof: every payout needs a reading that started after it was asked for. | The strictest meaning of "just before". A thousand merchants need a thousand readings, or a window in time that is the 300 seconds again. |

## Decision

Option B. The owner approved the design and its three recommendations on 2027-01-02.

1. **No hold.** A reading writes nothing to `payout_control` when it starts, and the gate does not ask whether a reading runs. A payout is not refused because the ledger is being read.
2. **The limit of a round is an amount for each clean reading**, no longer an amount for each minute. How large it is stays a separate approval.
3. **A reading that did not complete closes nothing.** No gap of evidence is opened for a run that failed, timed out or was abandoned, and a run past its deadline blocks nothing. What stays is the rule the gate has today: a payout entry and a first grant need a reading that completed no more than `evidence_max_age_seconds` ago, 300 seconds. A caller whose proof is older asks for a reading.

The rule for the round, at the end of a reading, in the commit that keeps its result:

- The reading reads the row of `payout_usage` of each currency in the snapshot in which it reads the ledger and the revision of the control: the `round_id` and the `round_amount`.
- It opens a round only when the reading is complete, `PASS` and `CLEAN`, the locked row of the control has the incarnation and the revision the reading saw, the `round_id` now is the one it saw, no stop of a staff member for every payout is open, and the row of the limits exists.
- The new round has the next `round_id` and `round_amount` = the `round_amount` now − the `round_amount` the reading saw. The run keeps the `payout_round_id` it opened, as today.
- A reading that finds a mismatch opens the block of the ledger in the commit that keeps it, as [0174](archive/0.21.0/0174-a-new-payout-entry-reads-one-control-row-and-a-block-of-the-payouts-has-one-cause.md) decided, and opens no round.

So the amount permitted after the last clean snapshot that opened a round is never above the limit, which is what the hold kept.

The model [`Round`](../models/settlement-gate/README.md) was written to disprove this, and did not. It takes the snapshot and the end of a reading as two steps, lets two readings overlap, and puts a grant and an entry before the snapshot, between the two and after the end, beside a mismatch, a correction, a failed reading, a stop of a staff member and its lift, an approval of the limits under a stop, and the age of a proof. The chosen rule keeps seven invariants in every bound that is a case, and in a search of 58 million states that is not one. Each weaker rule breaks what it was expected to break: without the subtraction, and with a reading of 0.23.0 beside the new gate, two limits; without the comparison of the `round_id`, a round that opens twice; under a stop of a staff member, a request for the limits that a reading made stale; a reading that did not end, or a proof of any age, a payout with no proof. Two results were not expected and are kept as cases:

- **The comparison of the revision does not bound the money.** Without it every invariant but the one that names it still holds. It keeps a reading from deciding about a control that a stop, a lift or a correction changed after the snapshot, which is why it stays, and it is not a reason to raise the revision more often.
- **A snapshot older than its time says keeps the limit and breaks the age.** It saw less, so more is carried. The reading stays on the primary because of the 300 seconds and not because of the limit.

What was read and tried in PostgreSQL 18:

- `SET TRANSACTION` and `SET LOCAL` take no snapshot. The first query of the reading does, and the time the run keeps as `read_at` is the `statement_timestamp()` of that query. A row of `payout_usage` read later in that transaction is of that snapshot: a grant that committed after it was seen neither in the amount nor in the ledger, and one that committed before the first query was seen in both.
- A grant locks the row of the control shared, then the merchant, then the row of `payout_usage`. The approval of the limits, `change_payout_batch_limit`, takes the lock of the budget, then the control shared, then the row of `payout_usage`. The end of a reading locks the control exclusive and then updates `payout_usage`. All three take the control before the usage, so they do not deadlock. **The end of a reading must not take the lock of the budget after the control**: the approval holds the budget and waits for the control. It takes the budget first or not at all. The lock of the control and the row are enough.
- The update at the end waits for a grant that holds the row and subtracts from the amount that grant left, and an update that names the `round_id` the reading saw changes no row after another reading opened the round.
- The amount of a round only rises within a round: a grant adds to it, a grant of an open reservation again adds nothing, and the evidence of the bank changes the unresolved amount alone. So the subtraction is never below zero, and the `CHECK` of the column refuses it if a later change breaks that.
- `change_payout_batch_limit`, as migration `0118` leaves it, binds a request to the incarnation, the revision, the `round_id`, the version of the limits and the limits before, and refuses at the approval when one of them changed. It needs a stop of a staff member from the request to the approval, and it compares the `round_id` with the largest `payout_round_id` of the runs of the incarnation. It neither raises the revision nor empties the round. With no hold its test for one is always true. Opening a round does not need to raise the revision for it: the `round_id` is compared by itself, and a round is not opened under the stop the function requires.

## What we gave up

- After a failed reading a payout can still be permitted, by the clean reading before it, for what is left of 300 seconds and of one limit. Before, a failed scheduled run closed the payouts until the next one completed.
- The limits of a round no longer bound an amount for each minute. Against damage that no reading finds, what leaves in an hour is one limit for each clean reading that opens a round, so it depends on how often a payout asks for one. Readings that callers share for 60 seconds bound that, and the amount is approved with this in mind.
- A mismatch in a wallet, a top-up or a transfer is found up to 30 minutes later than today, once the schedule changes. The reading blocks payouts only, so what is lost there is the time of the finding.
- While an instance of 0.23.0 runs a deciding round beside an instance that reads no hold, two limits can be permitted. Limits are approved only when no instance of 0.23.0 is left. No environment has a row of the limits today.
- One column more on the run, the amount it carried, and three columns of `payout_control` that are emptied now and dropped in 0.25.0.
- The model does not hold that a payout is always reached again. It holds that a failed reading leaves nothing behind, and the bounds of its cases end the readings. It leaves out the sharing of a reading, the order of the locks, a batch larger than one and a change of the incarnation.

## What changes in earlier decisions

- **0206**, "Verification": new entries and first grants are no longer held during a deciding reconciliation, and a failed run leaves no block. The round still advances once, for a clean pass of the same incarnation and revision, and a restore or a change of the clock still starts none.
- **0272**: no deciding run is taken over, because none stands. The revision no longer rises at the start and the publication of a round, so a grant is refused for an older revision only after a stop, a lift, a finding or a correction.
- **0172**, I3: a run that died before it kept its result leaves its start and no block. I4 is unchanged and is what the subtraction keeps.
- **0174**: the cause `EVIDENCE_GAP` is opened no more. A gap that an instance of 0.23.0 opens is still kept by the gate and closed by the next completed run, until the cause is removed in 0.25.0. Q2 becomes: a payout without a completed reading of the last 300 seconds is refused and blocks nothing.
- **0210**: a new stack no longer waits up to a minute for the first scheduled reconciliation. Its first payout asks for the reading.
- **0163**: the run is still kept and claimed by one instance for a slot. The slot becomes 30 minutes in the last change of #1262.

## What follows

| Change | What |
|---|---|
| 2 | The time of a reading of a large ledger, and the time limit that follows from it |
| 3 | money-service shares a reading that was asked for, for 60 seconds, in the database, without a new table or column. A kept run names the wallets, balance rows and reserved amounts that differ without all their amounts, so only a reading whose kept run gives back the whole answer is shared: a pass without the warning `RESERVED_DIFFERS`. After any other the next request reads again |
| 4 | payment-service asks for a reading before each run that moves money |
| 5 | The rule of this record: the round at the end of a reading, no hold, no gap of evidence, the migration. Approved again before the merge |
| 6 | The schedule of 30 minutes, the alerts, the runbooks and the views. Approved again before the merge. `LedgerNotReconciled` waits 40 minutes, `LedgerReconciliationSlotsMissed` counts the 12 half hours of 6 hours, `PayoutEvidenceGettingOld` counts refused payout entries in place of the age, and the alerts of the gap and of a run past its deadline are gone, with the field `runsPastTheirDeadline` and its gauge. The question whether a batch could be made names a wait that no reading ends also when the evidence is too old, so a merchant that waits for a limit does not make each run read the ledger. The gate, the making of a batch, its seal and its grant refuse as before |

Change 5 widens the constraint `payout_round_follows_a_clean_pass` of migration `0073`, which lets only a scheduled run open a round, and empties `deciding_run_id` in the commit that opens a round while an instance of 0.23.0 can still set it.

## When to decide again

- When a case of `Round` changes sides, or a test of change 5 finds an amount of a round that fell within a round.
- When the readings move to a replica. The age of a proof then needs the time of the data and not of the query.
- Before the limits are approved in an environment: the amount, with the number of readings in an hour that open a round.
- When the reading of the whole ledger no longer fits its time limit, which change 2 measures.

## Links

- [#1262](https://github.com/chrysaor/jaypay-rs/issues/1262)
- The model and its cases: [settlement gate](../models/settlement-gate/README.md), `round_*`
