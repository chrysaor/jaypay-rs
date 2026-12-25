# 0186. A quarantined checkpoint of the bank balance is repaired from its earliest wrong step, and its state keeps facts

## Release

0.21.0

## Status

accepted

## Context

A verification that finds the head checkpoint of the bank balance different from the ledger quarantines it, and a line added to an entry after it was posted becomes a finding, decision [0183](0183-the-checkpoint-of-the-bank-balance-is-verified-at-its-own-boundary-and-lines-added-later-are-findings.md). Until now one column held the eligibility, so a finding that opened over a quarantine overwrote it, and nothing repaired the quarantine. A revision of a day started from the reference of its original, decision [0185](0185-a-late-entry-of-a-completed-day-of-the-bank-balance-is-looked-for-at-each-completion-and-revises-the-day-in-rows-of-its-own.md), which a recount of the day could not move. The reviewed design of PR D of [#679](https://github.com/chrysaor/jaypay-rs/issues/679), D3, and its two reviews settled ten questions. This record keeps those that PR D-1 carries out.

## Options

For the state, decision D-Q1 and section 2 of the design:

1. Keep one eligibility column and move it between states.
2. Keep facts that do not overwrite each other, and derive the eligibility from them.

We chose 2. A finding that opens and closes over a quarantine leaves the quarantine, and one over a stopped history leaves it stopped.

For the mix of a binary at C1b with one at D, decision D-Q9:

1. A switch row that every writer reads before it uses a rule of D, turned on by a person once the old binaries are gone.
2. The release is the boundary: 0.21.0 is cut only with D-1 and D-2 in it.

We chose 2. A binary at C1b is on `develop` and in no release, images are published only from a release branch and a tag, and the switch would cost a table, a step of a person and a branch in each writer that 0.22.0 would delete, to guard against a binary that is never released.

## Decision

- Money migration `0062` adds every table of PR D, so D-2 adds no migration: the run of a repair, its reads and its candidate, the replacement, the restart and the requests of a person, the batches and events of a finding, the accepted basis and the recount work. Every constraint is named and validated when it is added.
- The state of the checkpoint keeps `history_stopped`, `quarantined_from_checkpoint_id`, `lines_unseen`, `head_standing` and `verification_owed_for_checkpoint_id`, and reads the unsettled findings and the open repair from their rows. One function of the domain derives the eligibility, first that applies: a stopped history, an open incident as `INTEGRITY_FINDING`, a quarantine as `REBUILD_PENDING` with a confirmed candidate or `SUM_MISMATCH`, then the standing of the head. A constraint holds the column to the facts. The state is written only when a fact changes, under its revision.
- A chain is extended only while it is neither stopped nor quarantined, which decision 0183 did not hold to: a quarantined head gets no child, and the day is observed with the whole ledger. A chain with an open incident and no quarantine is still extended, because each step scans for further lines.
- A finding is settled once an event closes it. The gauge of the findings counts the unsettled ones, a new one the lines the last finished scan saw without a finding, and `BankBalanceLedgerIntegrityFinding` fires on either. When the findings cannot be read, the verification keeps the eligibility it last wrote, so a table that is locked does not stop the verification from being recorded.
- The worker `repair-bank-balance-checkpoint` runs each minute on one instance at a time under a session advisory lock of its own, and every write takes the lock of the comparison and reads the activation. A run is bound to the revision of the state, its head, generation and quarantine, and is superseded when they change. It walks the chain from the root, checking the root against its closed set and each increment against what it adds counted now and against the prefix validated before it, and names the earliest wrong step. A broken lineage, sums that overflow, a step that cannot be read or a walk that finds nothing widen the scope to the root. The walk stops at the first wrong step, because later steps rest on it.
- It then reads the ledger closed at the boundary of the head until two complete reads, each in its own transaction, agree, and writes the candidate with the pending revision of the state. Two complete reads that differ open an incident and keep both, and the run is not superseded until a person disposes of it. An incomplete read is kept and read again. A read writes no finding: the scans of the steps and the verification do.
- A writer seen as changed or unreadable while the head is frozen stops the history, as for the comparison.
- A head that owes a verification passes the debt on to the next head, and the verification runs while it is owed, whatever the age of the last one.
- Each completed day that can be revised gets basis number 1 in the transaction that completes it: the reference and the tail of its original, or the published total and tail of a `CHECKPOINT` original. A late revision is the accepted total minus the accepted tail plus the tail now, and writes the next basis with its row. `changed_from_the_original_reference` becomes `changed_from_the_original`, beside `original_basis`, decision D-Q10, and `0061` stays as it was merged.
- `GET /ledger/bank-balance/checkpoint` answers the facts, the eligibility, what keeps the checkpoint from being trusted, the head, the open repair with its reads and its candidate, the open works and a page of the findings. Gauges and five alerts follow the repair, the candidate, the reads that differ, the recount and an owed verification.

## What we gave up

- The release boundary rests on a rule and not on code. When D moves to a later release than 0.21.0, or a release candidate with C1b alone is deployed on a shared database, D-Q9 is decided again. An environment that runs builds of `develop` is brought to one build before a person takes a step of D-2.
- A quarantined chain gets no child, so the streak of days that C2 counts starts again after the repair.
- A candidate waits for the approval of a person, which comes with D-2, and a finding stays unsettled until then. Until C2 nothing but evidence waits on them.
- Two reads of a candidate, and a third by the owed verification, each read the closed ledger. PR F measures them at 10 million entries.

## When to decide again

When the condition of D-Q9 above holds, when PR F measures the reads of the repair, and at the activation in C2.

## Links

- [#679](https://github.com/chrysaor/jaypay-rs/issues/679)
- [Decision 0183](0183-the-checkpoint-of-the-bank-balance-is-verified-at-its-own-boundary-and-lines-added-later-are-findings.md)
- [Decision 0185](0185-a-late-entry-of-a-completed-day-of-the-bank-balance-is-looked-for-at-each-completion-and-revises-the-day-in-rows-of-its-own.md)
