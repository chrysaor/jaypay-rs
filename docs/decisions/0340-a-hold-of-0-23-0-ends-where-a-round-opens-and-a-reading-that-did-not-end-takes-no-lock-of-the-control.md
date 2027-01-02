# 0340. A hold of 0.23.0 ends where a round opens, and a reading that did not end takes no lock of the control

## Release

0.24.0 (unreleased)

## Status

accepted. This is change 5 of [#1262](https://github.com/chrysaor/jaypay-rs/issues/1262): the code now follows [0339](0339-a-round-opens-at-the-end-of-a-clean-reading-less-what-the-reading-saw-and-nothing-holds-the-payouts-while-it-reads.md). The schedule, the alerts and the views are change 6.

## Context

0339 chose the rule of the round and left to its fifth change what the code meets on the way: the hold and the gap of evidence that an instance of 0.23.0 still writes, the constraint of migration `0073` that lets only a scheduled run carry a round, and the places that took the lock of the control only for the hold. Each was read in the code and tried on PostgreSQL 18 before it was changed.

- The start of a scheduled run, the sweep and the end of a run that was not read each locked `payout_control`, to write the hold or the gap of evidence. Without either they write nothing there.
- payment-service held a run that pays the merchants as `LEDGER_UNREAD` while money-service counted a scheduled run past its deadline. money-service no longer refuses for it, so the two would disagree until the sweep.
- `approve_payout_batch_limit` of migration `0118` still refuses while `deciding_run_id` is set. No code of 0.24.0 sets it, and an instance of 0.23.0 does.

## Options

| | What | What it keeps and costs |
|---|---|---|
| A | Empty the hold of 0.23.0 in the migration and in the commit that opens a round, as 0339 said. | The hold ends with the first round this release opens. Under a stop of a staff member for every payout no round opens, so a hold that 0.23.0 wrote there stays and the approval of the limits is refused until a reading opens a round after the lift. |
| B | Empty it at the end of every completed reading. | The approval is never refused for an old hold. A reading would write the control without opening a round, which 0339 did not decide and the model does not hold. |
| C | Change `approve_payout_batch_limit` so that it no longer asks. | One function more is replaced, and an instance of 0.23.0 that holds would no longer keep the limits from changing under it. |

## Decision

Option A, and the rest as 0339 said it. What the code does now:

1. **The round.** The commit that keeps a reading opens the round with one `UPDATE` of `payout_usage` that names the `round_id` the reading saw and subtracts the amount it saw. It runs only for a reading that completed as `PASS` and `CLEAN` and whose incarnation and revision are those of the locked control before that commit raises the revision. The statement itself requires an enforced control with the algorithm of the reading, a row of `payout_total_limit` and no open stop of a staff member for every payout. A reading that saw no row of `payout_usage` opens none. The run keeps `payout_round_id` and the new column `payout_round_carried`. Opening a round does not raise the revision.
2. **A reading of any reason opens a round.** Migration `0121` replaces `payout_round_follows_a_clean_pass` without the reason and adds `payout_round_carried_is_of_a_round`, both not validated under a lock wait of 5 seconds, and migration `0122` validates them, so no release starts with a constraint that is not checked. 0.23.0 runs on that schema: it writes a round only on a scheduled run and never the new column.
3. **The locks.** The end of a reading takes the control exclusive and then the row of `payout_usage`, and never the lock `payout-budget`. The claim of a slot, the sweep and the end of a run that was not read take no lock of the control. A slot is therefore claimed and read while the row of the control is missing, and its run is kept without a block.
4. **What 0.23.0 left.** Migration `0121` empties `deciding_run_id`, `deciding_incarnation` and `deciding_revision`, and the commit that opens a round empties them again. No code of 0.24.0 reads them. The gate no longer asks for a hold or for a run past its deadline. A block `EVIDENCE_GAP` is opened by no code, and one that is open is still read by the gate and closed by the next completed run that saw it. The columns and the cause are dropped in 0.25.0.
5. **payment-service** no longer holds new payouts for `runsPastTheirDeadline`. The field and the gauge stayed until change 6, which removed them.
6. **A subtraction below zero is not guarded in the statement.** The `CHECK` of `round_amount` refuses the commit, the reading is not kept and the sweep abandons it, so a change that lets the amount of a round fall is seen as readings that do not complete and not as a round that silently stays.

What the old publication asked and this rule does not: that the pass was read within the age of the evidence, and that the run was scheduled. The end of a reading is the publication, so there is no stored pass that could grow old, and a pass that is kept late still subtracts what it saw.

## What we gave up

- A hold that an instance of 0.23.0 writes under a stop of a staff member for every payout refuses the approval of the limits until the stop is lifted, a clean reading ends and the stop is set again. A test fixes it. Limits are approved only when no instance of 0.23.0 is left, as 0339 said.
- While the row of the control is missing, the ledger is read each slot although no payout can be recorded.
- The four fixtures of the hold in `tests/payout_obligations/verification.rs` test SQL that only the tests hold. They stay until the columns are dropped.
- The alert `PayoutReconciliationPastItsDeadline`, the alert `PayoutEvidenceGapOpen` and the word `RUN_PAST_ITS_DEADLINE` of the Payout stop page said more than the code did until change 6, which removed them.

## When to decide again

- When an environment has limits approved while an instance of 0.23.0 still runs there.
- When a reading is not kept because the `CHECK` of `round_amount` refused it.
- With the drop of the three columns and of the cause `EVIDENCE_GAP` in 0.25.0.

## Links

- [#1262](https://github.com/chrysaor/jaypay-rs/issues/1262)
- [0339](0339-a-round-opens-at-the-end-of-a-clean-reading-less-what-the-reading-saw-and-nothing-holds-the-payouts-while-it-reads.md)
- `backend/services/money-service/tests/payout_batches/rounds.rs`
