# 0174. A new payout entry reads one control row, and a block of the payouts has one cause

## Release

0.21.0

## Status

accepted

## Context

Decision 0172 gives money-service the two permissions of a payout and says that a stop, a finding, a correction and a lift lock one fixed row and raise its revision. [#729](https://github.com/chrysaor/jaypay-rs/issues/729) builds the first of them, P1, the payout entry of the ledger. In 0.20.0 the stop lives in `payout_stop` of payment-service:

- payment-service reads the stop and then asks money-service for the entry, so a stop that commits between the two prevents nothing.
- A run of payment-service writes the stop when it reads a mismatch, so a mismatch that money-service finds by itself stops nothing, and a run that dies loses the finding.
- One row is in force for each scope. A stop by staff keeps a stop of the ledger from being written, and the lift by staff lifts both.
- A lift reads no reconciliation. A lift that compared the number and the start of a run was tried in [#726](https://github.com/chrysaor/jaypay-rs/pull/726), and a run with a higher number that read an older snapshot lifted on old evidence.

The design was reviewed before any code on 2026-12-18. The review approved the control row and asked for the conditions this record keeps, and the owner answered the six questions of the design with it.

## Options

For where a new payout entry reads a stop:

- **A. The open rows of the blocks, locked `FOR SHARE`.** With no block open there is no row to lock, so a stop that is inserted next and the payout do not see each other.
- **B. One row that always exists, `FOR SHARE` for a payout and `FOR UPDATE` for whatever changes the control.** The payout ends first or the stop commits first.
- **C. A lock outside PostgreSQL.** The review refused a lock service, Redis and a workflow engine for this.

For what lifts a block of the ledger:

- **D. The number and the start time of a run.** The model `ReviewGate` of #727 keeps the counterexample as `id_order`.
- **E. The revision a clean run read in the snapshot that read the ledger equals the revision of the locked row.**

The six questions of the design:

- **Q1. Hold P1 while a reconciliation reads.** Now, or with the limits of [#732](https://github.com/chrysaor/jaypay-rs/issues/732).
- **Q2. A scheduled reconciliation that fails.** Blocks every payout, or only alerts.
- **Q3. An empty ledger, `NOT_APPLICABLE`.** Evidence for a lift, or not.
- **Q4. A lift of a block of the ledger forced by staff.** Allowed, or not.
- **Q5. A stop of one merchant by staff.** Enforced at P1, or left to payment-service.
- **Q6. The other holds of payment-service.** Moved now, or with [#735](https://github.com/chrysaor/jaypay-rs/issues/735).

## Decision

B and E, and for the questions:

- **Q1** waits for #732. Until then this is a stage that does not meet decision 0172 in full: nobody claims that what is paid before a finding is bounded, or that a dispatch is safe, before #731 to #733 and the approved limits of #732.
- **Q2** blocks every payout as an evidence gap. A request refused before it registered a run is not a failed run. A run past its deadline that nobody ended and scheduled evidence that is missing block too, read by P1 itself, so that a stopped scheduler does not leave payouts open.
- **Q3** never lifts a block of the ledger. A complete read of a ledger that is verified empty may close an evidence gap. No entry is created only to lift a block.
- **Q4** is refused, for a block of the ledger and for an evidence gap.
- **Q5** is enforced at P1 against the merchant of the request. A block of every payout always applies.
- **Q6** waits for #735. Those holds stay checks of payment-service before P1, and nobody claims that P1 enforces them.

The rules:

- `payout_control` holds one row, with `incarnation` and `revision`. A new payout entry locks it `FOR SHARE` in a short READ COMMITTED transaction before any other row, and reads the open blocks in a new statement, which sees a stop that committed while it waited. No row, and a lock that is not given within 2 seconds, refuse the entry.
- A block has one cause, `STAFF`, `LEDGER` or `EVIDENCE_GAP`, and one scope, every payout or one merchant. One block is open for each scope and cause, and each further command or finding is an event of it. A stop, an observation, a lift and a governed correction of the ledger lock the row `FOR UPDATE` first and raise the revision in the commit. An ordinary entry does not raise it, because that would put unrelated entries in one line.
- A repeat of a recorded payout is a fact of the ledger. It is answered under a stop, without the control row, after the entry and the fingerprint of its command were compared. It permits no send.
- Staff stop and lift by a command with a key. `payout_control_command` keeps the key, the fingerprint, the staff member and the result of each, also of a lift that was refused. The same key and content answers the stored result, and another content under the key is refused. A lift names one block and the revision and incarnation the staff member read, closes that block only, and is refused when the control changed since. Staff lift only a block of the cause `STAFF`.
- A stop is in force once it committed. A stop that is not given the row within 5 seconds says that it was not committed.
- A block of the ledger is lifted only by a run registered for it after the request, complete, `PASS` and `CLEAN`, of the current incarnation and a supported algorithm, whose revision equals the revision of the locked row. An evidence gap is closed by a completed run that saw it. A mismatch of the current incarnation opens or observes the block of the ledger also when the revision it read is old.
- The incarnation is changed by hand after a restore, under an outage of new payouts, and evidence of another incarnation never permits anything.

The second pull request settles what the review left to a stated policy:

- The control enforces nothing until `enforced_since` and `evidence_max_age_seconds` are set together, which the cutover does. No default stands in for the age: a control without one is not enforced, and an enforced control with no completed run of its incarnation young enough refuses a new payout entry, as does a scheduled run still running past its deadline.
- A mismatch read under another incarnation opens or observes the block of the ledger too. It is a finding about the ledger, and treating it as a new incident stops more, never less. It closes no evidence gap. A gap that was last observed under an earlier incarnation is closed by the first complete run of the current one, which began after the change.
- Only a scheduled run that failed, timed out or was abandoned opens an evidence gap. A run that was asked for and did not complete opens none, so that no caller of a read stops the payouts by making it fail. A completed run is applied whatever asked for it.
- The control row names the algorithm of the reconciliation it accepts, `algorithm_version`. A run of another algorithm closes no gap, lifts nothing and is no young evidence. A release that changes the algorithm changes the row in its migration and raises the revision.
- The governed corrections that raise the revision are the adjustment of the ledger, approved or made alone, the settlement of the direct top-ups and the recount of a balance row. Each takes the control row before any other lock and stays possible under a stop.
- A run ends also while the row of the control is missing, and then writes no block and logs an error: a new payout entry is refused without the row whatever the blocks say, and the reconciliation must not stop with it. A row that is not given in time is different, the end of the run fails and the sweep ends it later.
- A control row that was not given says nothing about the ledger, so it opens no block. Nothing waits for it longer than a command does, 5 seconds: the end of a run tries again until the deadline of the run and then ends it as timed out, the sweep leaves the runs to its next turn and the slot is still claimed, and a correction answers 503 `PAYOUT_CONTROL_NOT_READ` with nothing changed. A correction that is refused raises no revision, and an adjustment that is answered 503 for the control is taken back out of what a staff member did alone that day. A read that was asked for and failed ends without the control, because it changes no block.
- The lift of a block of the ledger is a command of its own, kept as `REQUESTED` before its read starts. Its read closes the block it names and no other, also not an evidence gap that it could close. A command whose read never ended is given up when it is asked again a minute later, and a refused or given up command never lifts by a repeat: the lift is asked again under a new key. The read of a lift has a connection of its own in the pool of the reconciliation, 3 for each instance, so that it cannot take the one of the scheduled run.

The work is three pull requests: the schema, P1 and the commands of staff; the reconciliation, the evidence that ran out, the revision of a correction and the lift; the cutover of payment-service with its pause, the import of the open stops under `payment-stop-<stopId>` and a record of the activation. A merge is not the activation: payment-service keeps its own stop until the cutover.

## What we gave up

- Every new payout entry passes one row. Shared locks do not wait for each other, but a stop waits for every entry in flight, and an entry behind a stop waits up to 2 seconds. PostgreSQL lets a new `FOR SHARE` join the holders of a row past a waiting `FOR UPDATE`, so overlapping payouts alone could keep a stop waiting until it gives up. Each of them therefore takes a transaction advisory lock of the control before the row, shared for a payout and exclusive for whatever changes the control, whose queue is in the order of arrival: a payout that arrives behind a waiting stop waits for it and reads it. Throughput, lock waits and MultiXact use are measured in [#734](https://github.com/chrysaor/jaypay-rs/issues/734) before a row for each merchant is considered.
- A change that has nothing to do with a lift, such as a stop of another merchant, makes its evidence stale, and the lift is asked again.
- A reconciliation that fails stops every payout until one completes.
- A block of the ledger cannot be lifted while no reconciliation completes clean. The cause is repaired first.
- A mismatch stops every payout, also when it names one merchant, until #735.
- A payout that passed P1 before a stop still reaches the bank, and so does a repeat of a recorded payout that payment-service then sends. A release says that new payout entries are blocked, not that every transfer is prevented.

## When to decide again

- #731 adds P2 and the dispatch fence: a recorded payout then needs a permission of its own to be sent.
- #732 approves the limits: Q1 is decided with them.
- #733 fences the writers: an older instance of money-service and SQL outside the services stop being a rule of operation.
- #734 measures the control row under load.
- #735 moves the holds of payment-service and narrows a mismatch to a merchant.

## Links

- [#729](https://github.com/chrysaor/jaypay-rs/issues/729), [#727](https://github.com/chrysaor/jaypay-rs/issues/727), [#686](https://github.com/chrysaor/jaypay-rs/issues/686)
- [Decision 0172](0172-money-service-permits-a-payout-twice-and-a-payout-the-bank-did-not-answer-for-is-not-sent-again.md)
- [The models of the settlement gate](../../../models/settlement-gate/README.md)
