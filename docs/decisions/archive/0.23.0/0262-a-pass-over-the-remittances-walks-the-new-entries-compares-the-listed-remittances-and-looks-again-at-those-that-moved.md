# 0262. A pass over the remittances walks the new entries, compares the listed remittances and looks again at those that moved

## Release

0.23.0

## Status

accepted

## Context

remittance-service has the rules that judge one remittance against the ledger and the list of the remittances to compare, [0259](0259-a-remittance-is-judged-against-the-entries-its-state-asks-for-and-stays-listed-until-both-rest.md). money-service answers two questions about the entries of remittances, [the walk of the new entries](../../../api-contract.md#get-ledgernew-remittance-entries) and [the entries of named remittances](../../../api-contract.md#post-ledgerremittance-entries-by-id). A scheduled job has one contract, [0260](0260-a-scheduled-job-starts-once-in-a-slot-and-a-pause-ends-its-open-run-incomplete.md). Nothing ran the rules.

The totals of the ledger do not show two remittances whose entries were exchanged: the number of entries and their sum stay the same. Only a comparison of each remittance with its own entries shows it.

Four facts of the remittances shape a pass:

- A remittance moves while a pass reads it, and two of its moves do not write `updated_at`: the answer of the ledger to a bank claim and the next time of the sweep. An action of a person that changes what the row asks for, a closing without the bank or the acknowledgement of a payment after the refund, is a row of `review_action` and no column of the remittance.
- The id of an entry in the walk is the text between the parts of its key and need not be a UUID, and the key is longer than the 225 characters the question by id takes.
- A debit refunded under the request id of another remittance is told for both remittances, as `REFUND_BY_ANOTHER` for the one and as `REFUND` for the other.
- An instance of 0.22.0 stores a remittance without listing it.

## Options

For the engine of the pass:

- One engine in a crate for the passes of wallet-service, payment-service and remittance-service. The three share the lease and the rule of one step in one transaction, and differ in their phases and in every statement. A common engine would take each statement of a service through a method of a trait and add a layer that only passes calls through.
- A copy of the engine of wallet-service, without what 0.22.0 made it carry.

For when a remittance is judged:

- When `updated_at` is the same in two reads. The two moves that do not write it and the actions of a person would pass between the reads unseen.
- When everything the rules read is the same in two reads, the two facts from `review_action` included.

For a remittance that moved between the two reads:

- Leave it to the next pass. A pass would end `INCOMPLETE` whenever one remittance moved, which is most hours.
- Read it again at the end of the same pass, as the pass of wallet-service does.

For taking a remittance off the list:

- Lock its row while it is judged. The check would hold a lock the flow of the remittance waits for.
- Delete the row of the list only when the remittance still reads as it was judged, in the statement that deletes.

## Decision

The check is the job `check-remittances-against-the-ledger`, every hour from a quarter past the hour, in the contract of [0260](0260-a-scheduled-job-starts-once-in-a-slot-and-a-pause-ends-its-open-run-incomplete.md). Migration `0011` adds `scheduled_job` and `scheduled_job_change` as wallet-service has them, the place of the walk `remittance_ledger_place`, the passes `remittance_ledger_pass`, what they found `remittance_ledger_finding` and the actions of a person on a finding `remittance_ledger_finding_action`.

The engine is a copy, `adapter/ledger_pass.rs`. What has one shape in the three services is shared: the walk of the journal in money-service, the scheduled job, and the page of the admin console. The actions of a person on a finding have one shape too and are shared in a change of their own. The engines keep their names for the same steps and their tests the same names, so a fault found in one is looked for in the others by name.

A pass has three phases. Each step is one transaction, reads at most twice, asks the ledger once and writes at most three statements, and holds no connection while it asks.

| Phase | What a step does |
| --- | --- |
| `WALKING` | Reads a page of the new entries from the place of the walk. An id that is a UUID as the service writes it and has a remittance is put on the list. Every other id is kept as `ENTRY_WITHOUT_A_REMITTANCE` with the keys of its entries. The step that reads the last page moves the place. Then the open findings of that kind are asked about by id, 200 at a step: one whose remittance is there now is cleared and listed, one the ledger keeps nothing of is cleared, the others stay with what the ledger answered |
| `COMPARING` | Reads up to 200 listed remittances, asks the ledger about them and reads them again. A remittance that reads the same both times is judged. One that does not is kept as `NOT_COMPARED` |
| `LOOKING_AGAIN` | Does the same for the remittances this pass kept as `NOT_COMPARED`, and takes each one it can judge now out of the count of those not compared |

A remittance that agrees and rests leaves the list in the statement that moves the pass. That statement reads the remittance once more and deletes the row of the list only when every value the rules read is what was judged and no finding `ENTRY_WITHOUT_A_REMITTANCE` is open under its id. No row of a remittance is locked. A remittance that differs, still moves or was not compared stays listed. An id on the list that has no remittance leaves the list, and what the ledger keeps under it is a finding.

An id is a remittance only when it is the lower-case hyphenated form of a UUID. The same UUID in capitals, in braces or without hyphens is another id. An id longer than 225 characters is not asked about: its finding stays open with the keys the walk read and is counted in every pass. The ids of one question are distinct by how they are read.

A finding is cleared only by a step that judged its remittance or asked the ledger about its id. A walk that does not show an entry clears nothing.

A pass ends `INCOMPLETE` when it was asked to stop, when the ledger went back, when the walk did not reach the bound the ledger told, when that bound was the place, when an open entry was not asked about, or when a remittance was not compared. Otherwise it ends `MISMATCH` with a finding it saw and `PASS` without. A CHECK of the table refuses any other result. A ledger that refuses the walk with `LEDGER_WENT_BACK` or answers with another incarnation costs the walk its place in the same transaction, and the pass finds a place at the bound the ledger tells, as a first pass does.

While the ledger does not answer, a question about many remittances is halved down to one. One remittance the ledger fails for while it answers about an unknown id is `NOT_COMPARED`, and the pass goes on. When the ledger answers nothing, the pass gives its lease up and waits where it is. After 30 minutes without a step it ends `INCOMPLETE`: the walk goes on to the comparison without the entries it did not ask about, and the comparison counts what it did not read as not compared. Before a step asks whether the ledger answers at all, it reads again whether the pass was asked to stop, so a pause is followed by one question at most.

The check writes only its own tables and the list. The gauges are read by a worker of their own, `watch-the-check-against-the-ledger`, because a paused job takes no turn.

## What we gave up

A fault of the engine is mended in three places.

A remittance that agreed and rests is not read again by the pass over the list. An entry posted under its id later brings it back through the walk. An entry of it that is changed or lost later was not seen until the lap of [0265](0265-the-old-remittances-are-read-again-in-a-lap-and-what-it-finds-is-listed.md) read the old ones again, and is seen now when that lap comes to it.

A remittance that changes between the read of the deleting statement and its commit leaves the list as it was judged. No rule misses such a change today. The bank can still answer that it paid for a remittance whose refund was closed or was made by another request, and a person can acknowledge that, but the rules for these two read neither. A remittance refunded ahead of the bank, for which they do read both, rests only after the ledger took the answer of the bank and, when the bank had paid, after the acknowledgement.

A remittance stored by 0.22.0 before the first pass and without a new entry since is not on the list, and the pass over the list does not see it. The lap of [0265](0265-the-old-remittances-are-read-again-in-a-lap-and-what-it-finds-is-listed.md) reads it.

A pass has no common cutoff. A remittance is compared with what the ledger answers at that step.

The finding of an id longer than 225 characters is never cleared by the check.

The start moved from an hour after the pass before to a slot of the clock, with [0260](0260-a-scheduled-job-starts-once-in-a-slot-and-a-pause-ends-its-open-run-incomplete.md).

## When to decide again

The lap over the old remittances was built with [0265](0265-the-old-remittances-are-read-again-in-a-lap-and-what-it-finds-is-listed.md), which lists what the lap finds, so an open finding of a remittance is still on the list. When the lap reads the old entries of the journal too, which it does since [0264](0264-the-lap-over-the-remittances-reads-the-whole-journal-by-key-and-keeps-only-entries-alone-that-are-new.md). When the three engines have the same phases. When a pass over the list takes longer than the hour between two passes.

## Links

- [#899](https://github.com/chrysaor/jaypay-rs/issues/899)
- [0265](0265-the-old-remittances-are-read-again-in-a-lap-and-what-it-finds-is-listed.md), [0259](0259-a-remittance-is-judged-against-the-entries-its-state-asks-for-and-stays-listed-until-both-rest.md), [0260](0260-a-scheduled-job-starts-once-in-a-slot-and-a-pause-ends-its-open-run-incomplete.md), [0257](0257-a-pass-over-the-top-ups-reads-the-new-entries-the-listed-top-ups-and-the-open-findings.md)
- [States](../../../flow-states.md#check-of-the-remittances-of-remittance-service-against-the-ledger)
- [Limits](../../../limitations.md#remittance-service)
