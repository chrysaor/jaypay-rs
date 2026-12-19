# 0185. A late entry of a completed day of the bank balance is looked for at each completion and revises the day in rows of its own

## Release

0.21.0

## Status

accepted

## Context

A completed day of the bank balance is bound to its original, decision [0184](0184-a-completed-day-of-the-bank-balance-is-bound-to-its-observation-and-a-fence-stops-the-releases-before.md). The original read the ledger in one snapshot. An entry dated before the cut-off of the day whose transaction was still open then became visible after it, so the original does not hold it, and nothing kept the fact. The reviewed design of [#679](https://github.com/chrysaor/jaypay-rs/issues/679) asks that such an entry is found, that the days it was late for are revised, and that a day that cannot be revised is said to be so. This is C1b of the PRs the design lists, and the owner approved its decisions D1 to D7 on 2026-12-19.

## Options

For where a revision is kept, decision D1 of the design:

1. Write a revision as a new observation of its day.
2. Keep the figures of a revision in a table of its own and leave the table of observations to originals.

We chose 2. A revision then cannot be bound as an original of a day or counted as evidence of the shadow, by the schema and not by a filter.

For how a late entry that commits after the last completed day is found, decision D4 of the design:

1. Probe the ledger for it periodically.
2. Find it at the next completion of a day that can be revised, and hand the coverage that is still open over as an obligation when the chain ends at an activation or at a change of generation.

We chose 2. The entry is found later, not lost, and PR F of [#679](https://github.com/chrysaor/jaypay-rs/issues/679) measures what a probe would cost.

## Decision

- Money migration `0061` adds `bank_balance_late_entry_check`, `bank_balance_revision_work`, `bank_balance_comparison_revision` and `bank_balance_coverage_obligation`. A check and a revision are never changed. A work and an obligation keep how far they got.
- The originals of a generation and an algorithm with a watermark and a trusted generation form a chain in the order they were completed. The check of an original compares, in the five sums and both counts, the entries visible now from the watermark and before the cut-off of its base, the earlier original with the latest cut-off, with what the latest check against that base saw, or with the tail of the base. The result is `FIRST`, `NO_CHANGE` or `LATE_ENTRY`. A `LATE_ENTRY` writes in the same transaction a work over the days from the first one whose cut-off is after the earliest entry it saw to the last completed one.
- The comparison checks the day it completes in its own transaction when every earlier original has a check. Otherwise, or when the check fails, the day completes without it.
- The worker `revise-bank-balance` runs each minute on every instance whose comparison is on. Each run writes at most 100 missing checks in the order of the chain and then revises at most 31 days of the oldest open work, each in a transaction that takes the lock of the comparison and reads the activation, and stops after 10 seconds from its start with what it finished. The first item of a batch may take as long as a read of the ledger, so that a slow item still moves on. Each later item runs in a savepoint, and each of its statements may take only what is left of the 10 seconds, and one that does not finish is rolled back alone and runs first at the next run, so a batch holds the lock of the comparison little longer than its first item or its 10 seconds. A batch that fails writes nothing and is counted by `jaypay_bank_balance_revision_batches_failed_total`.
- A day of a work is revised when the entries visible now from the watermark and before the cut-off of its original differ from its last accepted tail, that of its latest revision or of its original. The revision keeps the tail and the total, `reference - tail + the tail now`, and the change from the reference of the original and from the last accepted total. It changes no outcome and no difference.
- A day without a watermark or a trusted generation is skipped. A work stops at a day before whose cut-off an entry has an integrity finding, or whose tail, read again, holds an entry with a line of any account posted after it. The revision then writes those lines to `bank_balance_integrity_finding` with `found_by` `REVISION`, as the checkpoint does, so the work waits there durably and the other works go on. Works and checks of another generation or algorithm are not run. The worker runs nothing until the generation it observes is the one of the state of the checkpoint.
- A comparison that starts a new generation writes an obligation `ABANDONED_HISTORY` for the chain of the old one, with its days and the base and the snapshot of its last check.
- Gauges count the days that cannot be revised, the originals without a check, the obligations, the work not run, the days owed, the open works and the age of the oldest, and the revisions of days a person resolved in the last 24 hours. Four alerts watch them.

## What we gave up

- A late entry that commits after the last completed day waits for the next completion of a day that can be revised, which is a bank day later or more.
- The same late entry can be found from two bases. A day is still revised once for each distinct tail.
- A work over many days reads the ledger again for each day. PR F measures whether overlapping works should be merged.
- An activation, which writes and sweeps the obligation of its chain, comes with C2. Until then the obligations are written and counted, and nothing works on them.
- The revisions are kept and counted, and the console shows them with PR D.
- A day completed before the fence of decision [0184](0184-a-completed-day-of-the-bank-balance-is-bound-to-its-observation-and-a-fence-stops-the-releases-before.md) has no original, so it is neither revised nor counted as a day that cannot be revised: its `completion_mode` `BEFORE_THE_FENCE` says so. Counting it would keep `BankBalanceDayNotRevisable` firing for 35 days after the upgrade, for a state that is known and does not change.
- Only the instance that advances the generation writes the obligation of the old chain, in the same transaction. Releases before 0.21.0 do not know the generation and can no longer complete a day, and the fence of decision 0184 and this one ship in the same release, so no instance advances it without writing the obligation.

## When to decide again

At the activation of the checkpoint in C2, and when PR F measures the cost of the works and of a probe.

## Links

- [#679](https://github.com/chrysaor/jaypay-rs/issues/679)
- [Decision 0184](0184-a-completed-day-of-the-bank-balance-is-bound-to-its-observation-and-a-fence-stops-the-releases-before.md)
