# 0182. The comparison of the bank balance keeps a checkpoint of finished transaction ids beside its sums

## Release

0.21.0

## Status

accepted

## Context

The comparison of the bank balance adds the entries recorded since the sums of the day before, and reads two days of the ledger again for the entries of transactions that commit late, [decision 0121](../0.17.0/0121-the-comparison-of-the-bank-balance-keeps-its-sums-and-reads-what-came-since.md). An entry committed later than that is missed until a verification sums the whole ledger again. Since [decision 0181](0181-every-ledger-row-carries-the-id-of-the-transaction-that-posted-it.md) each row carries the id of the transaction that posted it. The reviewed design of [#679](https://github.com/chrysaor/jaypay-rs/issues/679) keeps a checkpoint `(W, C, V)`: `W` is the oldest transaction id the snapshot of the read still sees running, `C` the cut-off, and `V` the sums of the entries whose id is below `W`, or that have none, and that are recorded before `C`. Every later entry before `C` is in the tail, which is read again each day. The design brings the checkpoint in shadow first: it is computed and compared, and decides nothing, until the evidence of many days says it is right. This is the first part of that step, B1 of the PRs the design lists.

## Options

1. Compute the checkpoint in its own transaction after the comparison.
2. Compute the old sums, the checkpoint, its tail and the whole ledger summed from its start in one statement, in the transaction of the comparison and under its lock.

The design chose 2. Only one statement reads one snapshot, so a checkpoint plus its tail that differs from the whole ledger of that statement is a fault of the checkpoint and not of the time between two reads.

## Decision

- Money migration `0058` adds `bank_balance_checkpoint`, rows that are only inserted: a root, `REBUILT`, sums the whole ledger, and each `INCREMENT` adds to the checkpoint it is built on the entries whose id was at or above its `W` and below the new one, and those below its `W` recorded between its cut-off and the new one. `bank_balance_checkpoint_state`, one row, names the head, the generation and the eligibility, and moves only from the revision it was read at.
- The generation is the incarnation of `payout_control` with the system identifier and the timeline of the cluster, when the role of the service may read them. The service asks whether its role may execute `pg_control_system()` and `pg_control_checkpoint()` before it calls them, so a role that may not keeps a chain on the incarnation alone. Another generation starts a new root, unless the chain stopped. A value that could be read and no longer can stops the chain as `GENERATION_UNKNOWN`. A `W` below the one of the head stops it as `WATERMARK_REGRESSED`. A cut-off before the one of the head leaves the chain as it is for that day. The statement that reads the ledger reads the incarnation again, and a shadow whose incarnation changed since the chain was read fails, so a chain is never extended with a ledger read in another generation. The control row is not locked for this, because the commands of the payout control write it. A stopped chain waits for a person, with B2 and later PRs of the design.
- Each comparison keeps one row of `bank_balance_observation`: the sums it compared, the checkpoint with its tail, the whole ledger summed from its start in the same statement, and the evidence: `BOTH_MATCH`, `OLD_DIFFERS` when the sums compared differ from the whole ledger and the checkpoint does not, `NEW_DIFFERS` when the checkpoint and its tail differ from the whole ledger, or `NOT_COMPARABLE`. The design puts this table in a later PR. It comes now so that the evidence is kept from the first day the checkpoint is computed.
- The checkpoint and its observation run in savepoints. When they fail, the day is compared with the sums alone as before, and the observation keeps why.
- The day is still decided by the sums of decision 0121, read in the same statement as the checkpoint. On mismatched sums it is decided by the whole ledger summed again of that statement.
- The gauges `jaypay_bank_balance_checkpoint_eligibility` and `jaypay_bank_balance_shadow_days`, and `jaypay_bank_balance_shadow_failed_days`, are read from the database, so every instance shows the same, and raise `BankBalanceCheckpointDiffers`, `BankBalanceCheckpointStopped` and `BankBalanceShadowFailed`.

## What we gave up

- The comparison reads the whole ledger in each statement. That is the reference the design asks for during the shadow, and it costs a full read a day until the checkpoint decides.
- The checks of the rows of a checkpoint against the ledger, the verification of a checkpoint and the test of a restore come with B2.
- The values of the new text columns are checked by the code only, as for the other enum columns.

## When to decide again

- When the evidence of the shadow lets the checkpoint decide the day, with the activation of the design.

## Links

- [#679](https://github.com/chrysaor/jaypay-rs/issues/679)
