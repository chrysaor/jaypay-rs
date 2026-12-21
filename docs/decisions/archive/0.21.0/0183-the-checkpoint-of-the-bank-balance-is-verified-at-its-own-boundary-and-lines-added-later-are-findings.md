# 0183. The checkpoint of the bank balance is verified at its own boundary, and lines added later are findings

## Release

0.21.0

## Status

accepted

## Context

[Decision 0182](0182-the-comparison-of-the-bank-balance-keeps-a-checkpoint-of-finished-transaction-ids-beside-its-sums.md) keeps a checkpoint `(W, C, V)` beside the sums of the bank balance, in shadow. The reviewed design of [#679](https://github.com/chrysaor/jaypay-rs/issues/679) also asks for two checks of that checkpoint before it can decide a day. A verification reads the ledger closed at a checkpoint's own `W` and `C` again and compares it with `V`. An integrity scan finds lines whose transaction id is not the one of their entry. The code posts an entry and its lines in one transaction, and the database does not enforce that. A line added to an entry after it was posted changes what a closed checkpoint covers, and no later step reads it. This is B2 of the PRs the design lists.

## Options

1. Verify the checkpoint in its own worker, on its own schedule.
2. Verify the head checkpoint in the run that verifies the sums of decision 0121, after that verification ended, with the same budget and the same wait for the lock of the comparison.

We chose 2. The verification of the checkpoint reads the whole ledger again, as the verification of the sums does. One schedule keeps the two reads together, and an existing setting keeps the time they may take and how long they wait for a comparison.

## Decision

- Money migration `0059` adds `bank_balance_checkpoint_verification`, rows that are only inserted. A row names the checkpoint, its `W` and `C`, the sums it kept and those counted again, the oldest transaction id the snapshot of the count saw running, the eligibility before and after, and the failure when it did not end.
- One instance verifies the checkpoint at a time: the run takes the advisory lock `bank_balance_checkpoint_verification` without waiting and holds it until its row is written, and another instance that finds it taken skips. A read that fails is rolled back to a savepoint, so the row of the failure is written under the same lock. Whether the checkpoint is due is read from the rows, not kept in an instance: it is due at every look of any instance, even when the sums are not, until a verification that changed or confirmed the eligibility of the head started after the last verification of the sums ended, and that verification read the head of now or ended before the head of now was written. Once it holds the lock, an instance checks again that no verification of the head of now has started since the sums were last verified, so two instances that both found it due do not both read the whole ledger. That check does not read the checkpoints, so when a comparison writes a new head between the verification of one instance and the lock of another, the other still reads the ledger once more. That costs one read in a rare race and changes no result. So a verification that could not write its result because a comparison held its lock too long, that failed before it wrote anything, that wrote its failure without the eligibility of the head, that found another instance verifying an older head, or whose instance stopped, runs again at the next look of whichever instance comes first.
- The verification reads the head, then sums the entries whose id is below its `W`, or that have none, and that are recorded before its `C`, without the lock of the comparison. That set no longer changes, so the read needs no lock. It writes its result under the lock against the checkpoint it read, not against the head of that moment:
  - Equal sums make the checkpoint `VERIFIED` only while it is still the head. A head that moved stays `UNVERIFIED` until it is verified itself.
  - Different sums make the state `SUM_MISMATCH` and quarantine from that checkpoint, which covers every checkpoint built on it. A later verification or step does not lift that. The repair comes with PR D of the design.
  - A verification whose sums are not counted again in time makes the head `VERIFICATION_FAILED`. The scan of the lines below runs after the sums in a savepoint of its own: when it does not end, the result of the sums still holds without reading the findings again, and the row keeps why the scan failed in `scan_failure`.
  - A checkpoint of a generation that is no longer the head's is recorded and changes nothing.
  - A stopped chain, `WATERMARK_REGRESSED` or `GENERATION_UNKNOWN`, stays stopped.
- Money migration `0059` adds `bank_balance_integrity_finding`: one row per line whose transaction id is not the one of its entry, with the entry, the line, both ids, and the step or the verification that found it. Two scans write it:
  - Each step of the chain checks every line closed below its watermark that has no finding yet, so a late line is found the first time a step closes its id, and lines one step left over are kept by the next.
  - Each verification checks every line of every account type.
  - While a finding exists, the eligibility is `INTEGRITY_FINDING`, unless the chain stopped, and the gauge `jaypay_bank_balance_integrity_findings` raises `BankBalanceLedgerIntegrityFinding`. Payouts and postings go on.
- `SUM_MISMATCH` of the eligibility raises `BankBalanceCheckpointMismatch`.
- Tests cover a prepared transaction and a transaction open in another database that hold `W`, a restore into another cluster with the incarnation copied, a promotion to a new timeline, entries of the legacy ledger without an id, a checkpoint wrong in one category with the same total, and a line added later to an entry for `BANK`, `RECHARGE_SUSPENSE` and another account type.

## What we gave up

- A finding stays until a person records an outcome, and the steps that do that come with PR D. Until then the eligibility stays `INTEGRITY_FINDING`. The checkpoint decides nothing yet, so this changes no comparison.
- The scan of each step selects the lines of `ledger_line` by `posting_xid`, which has no index, so it reads every line, as the whole ledger summed in the same statement already does each day during the shadow. Section 3.4 of the design leaves that index out, and PR F measures the scan at 1 and 10 million entries before an index is added. A scan that runs over the 30 seconds of the comparison fails the shadow of that day, and the day is compared with the sums.
- A scan keeps at most 1000 lines a run, chosen from the lines with no finding yet and limited before their ids are gathered, so the next run keeps the rest. The verification row counts them all.
- The cohort of a logical import, section 7 of the design, moves imported ids before the service starts. It belongs to the migration Job of PR E, which runs before the service, and comes with it.

## When to decide again

- When PR D brings the repair, the candidate and the approval, which also resolve a finding.

## Links

- [#679](https://github.com/chrysaor/jaypay-rs/issues/679)
- [Decision 0182](0182-the-comparison-of-the-bank-balance-keeps-a-checkpoint-of-finished-transaction-ids-beside-its-sums.md)
