# 0265. The old remittances are read again in a lap, and what it finds is listed

## Release

0.23.0

## Status

accepted

## Context

Since [0262](0262-a-pass-over-the-remittances-walks-the-new-entries-compares-the-listed-remittances-and-looks-again-at-those-that-moved.md) a pass of remittance-service over its remittances and the ledger walks the new entries of the journal and compares the listed remittances. A remittance that agreed and rests leaves the list, and nothing read it again. An entry the ledger lost or changed of it afterwards, two entries exchanged between two such remittances, and a remittance 0.22.0 stored that never got on the list were found by nothing. After a restore of the ledger the old remittances had to be compared by hand.

wallet-service closed the same gap with a lap at the end of each pass, [0258](0258-the-old-top-ups-and-the-old-entries-are-read-again-in-a-lap-that-begins-anew-when-the-ledger-went-back.md). The pass of remittance-service is a copy of that engine, with a step of two reads, one question to the ledger and three statements under a lease of 5 minutes.

A pass that gave the ledger up counted what was left in one transaction and ended in another, and an instance that died between the two let the next count the same remittances twice. That was mended, and the rule that came of it holds for the lap: a write that adds to a count and the write that moves a place or ends a pass are one transaction.

## Options

For a remittance the lap finds to differ:

- Keep the finding and leave the remittance off the list. The next lap would be the first to read it again, so a mended difference would alert for a lap, and an open finding of a remittance would no longer mean that an hourly pass reads it.
- List it with its finding, so the next pass compares it first and clears the finding once it is mended.

For what a lap reads:

- The remittances, then the journal in the order of its keys, as wallet-service does.
- The remittances in this change and the journal in the next, with its columns in the migration that reads them.

For a remittance that moves while the lap reads it:

- Look again in the same pass, as the pass does for a listed one.
- List it, count it as `NOT_COMPARED` and leave it to the next pass.

For a ledger that does not answer a step of the lap:

- Write why into the lap and end the pass in a second transaction.
- Write why and end the pass in one transaction.

## Decision

- A row of `remittance_ledger_lap` is one lap over the remittances in the order of their ids up to `remittances_until`, the last id there was when it began. One lap at most is open, by a unique index.
- After its last look at what it left, a pass takes the open lap or begins one, and writes `lap_id` and `lap_read_since` to its row. The phase stays `LOOKING_AGAIN`.
- A step reads up to 200 remittances that are not on the list, asks the ledger about them, reads them again and judges them by the rules of [0259](0259-a-remittance-is-judged-against-the-entries-its-state-asks-for-and-stays-listed-until-both-rest.md). One that agrees and rests stays off the list. One that differs, that still moves or that could not be judged is listed in the transaction that keeps its finding. A listed remittance is left to the hourly pass.
- The statement that moves the pass adds to the counts of the pass and of the lap and moves the place of the lap, from the place the step read from, and gives no row back when the lap is elsewhere. The step that reads fewer remittances than it asked for ends the lap in that statement. A step is still two reads, one question and three statements, and a unit test holds the statements of every step of the lap to that and the lease to three times the longest step with its waits.
- A pass reads of the lap for 20 minutes and not once it is 55 minutes old. One read tells the lap, the remittances and whether the time is over, by the clock of the database.
- The step that gives the place up after 409 `LEDGER_WENT_BACK` or another `incarnation` ends the open lap with `given_up_by` and begins one with `after_the_ledger_went_back`, in its transaction. A pass reads such a lap until it is 55 minutes old. A place that is empty already gives nothing up and begins no lap.
- A remittance the ledger does not answer for, while it answers otherwise, is kept as `NOT_COMPARED`, listed, and the lap goes on. A ledger that answers nothing leaves the lap where it is: one transaction writes why into `held_by` and ends the pass. A pause that asks the pass to stop ends it before the next question, also before the question whether the ledger answers at all, and the lap stays at its place for the next pass.
- A pass that ended because the lap was held ends by what its own hour showed, so it can be `PASS`. The lap tells that it stands still.
- No metric and no alert is added. `GET /remittance/ledger-passes` tells the lap of each pass, and the Remittance ledger check page where the newest is.
- Migration 0012 adds the table and two nullable columns of `remittance_ledger_pass`. 0.22.0 has no check of the remittances and runs on it.

It differs from the lap of wallet-service, 0258, in this:

| | wallet-service | remittance-service | Why |
| --- | --- | --- | --- |
| The journal | Read after the top-ups | Not read yet | It follows in a change of its own, with its columns |
| A remittance that still moves | Cannot be off the list | Listed by the lap | 0.22.0 stored remittances no pass listed |
| A ledger that does not answer | `held_by`, then the pass ends | `held_by` and the end of the pass in one transaction | The rule about counts and places above |

## What we gave up

The lap does not read the journal. An old entry whose key names a remittance that remittance-service does not have is found only by the walk of the new entries. [0264](0264-the-lap-over-the-remittances-reads-the-whole-journal-by-key-and-keeps-only-entries-alone-that-are-new.md) added the journal to the lap, so this no longer holds.

How long a lap takes is not measured. A pass gives it 20 minutes an hour and a step compares 200 remittances: about 3,500 an hour when every step takes the 69 seconds it may, and 240,000 when a step takes a second. Nothing alerts on a lap that is slow or held.

For up to 55 minutes of each hour after a restore, and 20 otherwise, money-service answers one question of the lap after the other.

A watermark that goes back without a refused walk, and a second restore while the place is empty, do not begin the lap again.

A remittance that moves while the lap reads it makes that pass `INCOMPLETE`, although the hour of the pass was whole.

`remittances_read` of a pass that read the lap is no longer the size of the list.

A remittance stored with an id below the place of the open lap is read by the next lap, and until then by the hourly pass while it is listed.

## When to decide again

When the lap reads the old entries of the journal, which it does since [0264](0264-the-lap-over-the-remittances-reads-the-whole-journal-by-key-and-keeps-only-entries-alone-that-are-new.md). When a lap was measured in production and takes longer than a loss may stay unseen. When the questions of the lap slow money-service down. When the three engines share their code.

## Links

- [#899](https://github.com/chrysaor/jaypay-rs/issues/899)
- [0258](0258-the-old-top-ups-and-the-old-entries-are-read-again-in-a-lap-that-begins-anew-when-the-ledger-went-back.md), [0259](0259-a-remittance-is-judged-against-the-entries-its-state-asks-for-and-stays-listed-until-both-rest.md), [0262](0262-a-pass-over-the-remittances-walks-the-new-entries-compares-the-listed-remittances-and-looks-again-at-those-that-moved.md)
- [States](../../../flow-states.md#check-of-the-remittances-of-remittance-service-against-the-ledger)
- [Runbook](../../../runbooks/remittances-against-the-ledger.md#the-lap-over-the-old-remittances)
- [Limits](../../../limitations.md#remittance-service)
