# 0258. The old top-ups and the old entries are read again in a lap that begins anew when the ledger went back

## Release

0.23.0

## Status

accepted

## Context

Since [0257](0257-a-pass-over-the-top-ups-reads-the-new-entries-the-listed-top-ups-and-the-open-findings.md) a pass of wallet-service over its top-ups and the ledger reads the new entries of the journal, the listed top-ups and the open findings. A top-up that agreed and can move no more leaves the list, and nothing read it again. A record the ledger lost of it afterwards, an entry from before the first place, and an entry of a transaction the walk passed were found by nothing. After a restore of the ledger the old top-ups had to be compared by hand.

payment-service has the same gap and closed it with a lap at the end of each pass, [0253](0253-the-old-payments-are-read-again-in-a-lap-at-the-end-of-each-pass.md).

A step of the pass may take a quarter of its lease: two reads, one question to the ledger and three statements, [0257](0257-a-pass-over-the-top-ups-reads-the-new-entries-the-listed-top-ups-and-the-open-findings.md). Several instances run the pass, and an instance of 0.22.0 may hold it during a rollout.

The owner decided three things before the code: the old entries of the journal are read again as well as the old top-ups, after the ledger went back a pass compares the new top-ups first and reads the old ones from the first for the time it has left, and a top-up an instance of 0.22.0 begins during a rollout may be found late.

## Options

For what a lap reads:

- The top-ups only. A top-up whose row is gone, and an entry no top-up of wallet-service owns that the walk passed, stay unseen.
- The top-ups, then the journal in the order of its keys with `GET /ledger/top-up-entries`, which 0.22.0 used and money-service still answers.

For what the part over the journal does with an entry of a top-up wallet-service has:

- List the top-up, as the walk of the new entries does. Every lap would list every top-up again, and the passes after it would read all of them at the cost 0257 took away.
- Nothing, because the part over the top-ups compared that top-up with every record the ledger keeps of it.

For the ledger that went back:

- Leave the lap at its pace, as payment-service does, whose pass then walks everything by itself.
- Begin the lap anew in the step that gives the place up, and let the passes read it without the limit of 20 minutes.

For where the lap moves:

- In a statement of its own, as payment-service does. A step of the lap would have four statements.
- In the statement that moves the pass.

## Decision

- A row of `top_up_ledger_lap` is one lap: first the top-ups in the order of their ids up to `top_ups_until`, the last id there was when it began, then the journal up to `entries_until`, the end the ledger told on the first page. One lap at most is open, by a unique index.
- After its last look at what it left, a pass takes the open lap or begins one, and writes `lap_id` and `lap_read_since` to its row. The phase stays `LOOKING_AGAIN`, which 0.22.0 knows and ends.
- A step reads up to 200 top-ups that are not in the list and judges them with the two reads of 0208, like listed ones. One that does not agree, or that moved, is listed, so the next pass compares it first. A listed top-up is left to the hourly pass.
- A step over the journal reads a page of 1,000 entries and opens `ENTRY_WITHOUT_A_TOP_UP` for an entry without a top-up of wallet-service, only when no such finding is open. It changes nothing of an open finding, because what such a finding shows, and whether an acceptance still holds, belongs to the step that asks the ledger about it. An entry of a top-up wallet-service has is not listed.
- The statement that moves the pass moves the lap, from the place the step read from, and gives no row back when the lap is elsewhere. A step is still two reads, one question and three statements, and a unit test holds the statements of every step of the lap to that.
- A pass reads of the lap for 20 minutes and not once it is 55 minutes old. One read tells the lap, the page of top-ups and whether the time is over, by the clock of the database.
- The step that gives the place up after 409 `LEDGER_WENT_BACK` or another `incarnation` ends the open lap with `given_up_by` and begins one with `after_the_ledger_went_back`, in its transaction. A pass reads such a lap until it is 55 minutes old. A place that is empty already gives nothing up and begins no lap, so a ledger that refuses every walk does not hold the lap at its start.
- A top-up the ledger does not answer for, while it answers for another, is kept as `NOT_COMPARED` and the lap goes on. A ledger that answers for none, and a page of the journal without an answer, leave the lap where it is, write why into `held_by` and end the pass.
- No metric and no alert is added. `GET /wallet/ledger-passes` tells the lap of each pass, and the Top-up ledger check page where the newest is.
- Migration 0017 adds the table and two nullable columns of `top_up_ledger_pass`. 0.22.0 names its columns and runs on it.

It differs from the lap of payment-service, 0253, in this:

| | payment-service | wallet-service | Why |
| --- | --- | --- | --- |
| After the ledger went back | The lap keeps its place | The lap is given up and begins anew, without the 20 minutes | The pass of payment-service then walks and compares everything itself, the pass of wallet-service does not |
| The journal | Not read by the lap | Read after the top-ups | payment-service finds an entry through its payment, and wallet-service has entries no top-up of its own names |
| Where the lap moves | A statement of its own | The statement that moves the pass | The step of wallet-service is bound to three statements |
| When a lap begins | When there are payments before those of the pass | Always | The pass of wallet-service has no bound of its own among the ids to compare with |
| `held_by` | A ledger that tells no payout | A ledger that does not answer | money-service 0.23.0 is deployed before wallet-service, so there is no older answer to wait out |

## What we gave up

How long a lap takes is not measured. A pass gives it 20 minutes an hour, a step compares 200 top-ups or reads 1,000 entries of the journal, and the journal holds the entries of every flow, payments included. Nothing alerts on a lap that is slow or held.

For up to 55 minutes of each hour after a restore, and 20 otherwise, money-service answers one question of the lap after the other.

A watermark that goes back without a refused walk, and a second restore while the place is empty, do not begin the lap again.

A finding the lap opens for an entry without a top-up shows the entries of one page until the next pass asks about it, and cannot be accepted before.

A top-up under an open finding that is not listed is read by the pass and by the lap, and counted twice in `top_ups_read` of that pass. `entries_walked` and `top_ups_read` of a pass that read the lap are no longer small.

`top_ups_until` is taken from every row of `top_up`, copied ones included, which the lap passes over.

A lap does not move while 0.22.0 runs the passes, and a top-up 0.22.0 began that never reached the ledger waits for the lap.

## When to decide again

When a lap was measured in production and takes longer than a loss may stay unseen. When the questions of the lap slow money-service down. When 0.22.0 is no longer the oldest release to go back to: the test of the lap beside the statements of 0.22.0 goes then.

## Links

- [#899](https://github.com/chrysaor/jaypay-rs/issues/899)
- [0253](0253-the-old-payments-are-read-again-in-a-lap-at-the-end-of-each-pass.md), [0257](0257-a-pass-over-the-top-ups-reads-the-new-entries-the-listed-top-ups-and-the-open-findings.md)
- [States](../../../flow-states.md#check-of-the-top-ups-of-wallet-service-against-the-ledger)
- [Runbook](../../../runbooks/wallet-top-ups.md#the-check-of-the-top-ups-against-the-ledger)
- [Limits](../../../limitations.md#wallet-service)
