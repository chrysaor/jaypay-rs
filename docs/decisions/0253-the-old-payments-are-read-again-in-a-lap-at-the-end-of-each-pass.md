# 0253. The old payments are read again in a lap at the end of each pass

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

The pass of payment-service reads a payment once, between one and two hours after its request, and again only while it has an open finding, a late entry or a payout under way. An entry of the ledger that is changed or lost after that, and a payout that changes after it agreed, were seen by nothing but the totals of a merchant, [0215](archive/0.22.0/0215-the-check-of-the-payments-reads-what-is-new-and-a-pass-speaks-only-for-what-it-read.md) and [0251](0251-the-pass-over-the-payments-judges-their-payouts-and-a-payout-that-started-waits-in-a-list.md).

Instances of 0.22.0 run the same pass during a rollout. What 0.22.0 does with a phase it does not know was read in its code at the tag `v0.22.0`: it takes the lease with an `UPDATE` that commits by itself, then fails to read the name of the phase, and never gives the lease back. It would hold the pass for 5 minutes at each turn and do nothing. The names of the phases are also in a `CHECK` of the table.

## Options

For where the old payments are read:

- A new phase. 0.22.0 holds the lease on it without doing anything, so the pass stands still for as long as such an instance takes turns.
- In the phase that looks back, before the new payments, with the place in new columns of the pass. The new payments are then compared up to 20 minutes later in every pass, and 0.22.0, which copies no column it does not know into the next pass, loses the place.
- At the end of the last phase, after its last refund, with the place in a table of its own.

For how much a pass reads: a number of payments, or a time. A number has to be guessed for a ledger whose speed is not known.

## Decision

- One row of `payment_ledger_lap` is one time through the payments and then the refunds, in the order of their ids. It keeps its bounds, the last payment and refund read, how many were read, and when it began, moved and ended. At most one is open, by a unique index.
- A pass begins a lap when none is open and it has payments or refunds before its own: the bounds are its `compare_from` and `refund_compare_from`, so a lap reads only what a pass compared before. They do not move during the lap.
- The lap is read in `LOOKING_AGAIN_AT_REFUNDS`, after the last refund the phase has, so the walk, the new payments and the new refunds are done first. `lap_id` of the pass says that it reads the lap, and `lap_read_since` since when.
- A step reads up to 200 payments or refunds and judges them with the code of the other phases, debit and payout together, and opens and clears findings by the same rules. It moves the lap in the transaction of the step with the place it read from in the condition, and a step that moves no row writes nothing.
- The pass ends 20 minutes after `lap_read_since`, when it is 55 minutes old, or when the lap ends. The times are those of the database. A lap that ended is followed by a new one in the next pass.
- A payment that moved during the question or cannot be read is a `NOT_COMPARED` finding. The lap goes past it, the pass ends `INCOMPLETE`, and the next pass looks back at it first.
- An answer that tells no payout, of a money-service before 0.23.0, moves nothing: the step writes why into `held_by` and the pass ends. The lap would otherwise say it read payments whose payout it did not judge.
- 0.22.0 does not know the table or the columns. A pass it starts reads no lap, and one it takes over in the last phase it ends. The place stays, and the next pass of 0.23.0 goes on from it. A test stands for this with an instance that has no time for the lap, not with the binary of 0.22.0.
- After the ledger went back nothing changes, [0216](archive/0.22.0/0216-a-place-in-the-journal-is-given-up-for-good-and-an-entry-without-a-payment-is-asked-for-again.md): the pass that sees it compares everything from the first payment by itself. It begins no lap, and an open lap keeps its place.
- `GET /payment/ledger-passes` shows the lap of each pass. No new alert and no new phase.

Measured once, on one machine, with payment-service as a debug build, money-service and both databases on it: 4000 payments, 1000 of them with a debit and none with a payout or a finding, were read in 20 steps of 200, each in 23 to 30 ms, 0.49 s together. Nothing was measured with payouts, with findings, with a network between the services or at the size of production.

## What we gave up

How long a lap takes in production is not known, and nothing alerts on a lap that takes days. A pass that needs its whole hour for what is new reads nothing old.

Between two steps of the lap nothing waits, so for up to 20 minutes of every hour money-service answers one question of 200 payments after the other.

After a restore the payments the lap read before it are not read again by the lap until the next one. The pass that saw the restore read them once.

The fields of the lap in `GET /payment/ledger-passes` are the lap as it is now. What a single pass read of it is only in its counters. An old payment with an open finding is read twice in the pass whose lap reaches it and counts twice there. The result and the metrics come from the rows of the findings and count it once.

A payment that is `NOT_COMPARED` by the lap makes the pass `INCOMPLETE`, as it does in the other phases.

An entry of a payout whose payment does not exist is still seen by nothing.

## When to decide again

When a lap was measured in production and takes longer than a loss may stay unseen, when the questions of the lap slow money-service down, or when the owner decides what a restore of the ledger has to do with the lap.

## Links

- [#899](https://github.com/chrysaor/jaypay-rs/issues/899)
- [States](../flow-states.md#check-of-the-payments-against-the-ledger)
- [Runbook](../runbooks/payments-against-the-ledger.md#the-old-payments-are-read-again)
- [Limits](../limitations.md#payment-service)
