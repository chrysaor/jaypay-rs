# 0162. The comparison of the bank balance keeps a checkpoint by transaction id, and a second query verifies it

## Release

0.20.0

## Status

accepted

## Context

The comparison of the bank balance keeps its sums up to `summed_until`, 2 days before the cut-off, and adds the lines recorded since, decision [0121](../0.17.0/0121-the-comparison-of-the-bank-balance-keeps-its-sums-and-reads-what-came-since.md). A kept sum is right only while no transaction stays open longer than those 2 days, which nothing enforces. No second computation checks a kept sum, and a wrong one shows as `DIFFERENCE_FOUND`, the outcome of a real difference with the bank. [#679](https://github.com/chrysaor/jaypay-rs/issues/679) lists the four ways a sum goes wrong.

On 2026-12-15 the owner asked for sums that cannot go wrong unseen and for code that keeps to its principles. A design document of that day named four options, and an external design review of the same day requested changes and approved three of its parts in principle. The owner made that review the basis of #679.

This record is step 1 of #679. It changes no code: decision 0121 describes what runs until steps 2 to 5 are merged.

## Options

The first four are from the design document, the fifth from the review.

- **A. Keep the time cursor and add three things.** A-1, a `transaction_timeout` on every connection of every service, so that no transaction lives 2 days. A-2, no `UPDATE` or `DELETE` on the journal for the account of the service. A-3, the whole ledger summed again once a day and compared with the kept sums, with its own record, gauge and alert. The smallest change. With A-1 the comparison is right only because of a setting of the connections, in another place than its code.
- **B. A cursor by transaction id.** Each entry records `pg_current_xact_id()`, and the cursor moves only up to `pg_snapshot_xmin(pg_current_snapshot())`, below which every transaction has ended. No assumption about how long a transaction lives. It adds a column to the journal and a time in which two releases write together, and it does nothing about a changed row or a defect of the code, so it needs A-2 and A-3.
- **C. A balance row for the `BANK` account.** The balance at the cut-off is the row less the lines after the cut-off, and no sum is kept. Every top-up and every payout changes that one row, the wait of [#488](https://github.com/chrysaor/jaypay-rs/issues/488) and of decision [0129](../0.18.0/0129-the-code-of-the-ledger-keeps-the-balance-row-of-a-merchant-and-no-trigger-does.md) for the whole service, and the row is one more kept sum that needs the same verification.
- **D. Read from a place that is not the database of the transactions.** The read model of the ledger, [#218](https://github.com/chrysaor/jaypay-rs/issues/218), does not exist. The ClickHouse copy copies everything each minute, decision [0088](../0.15.0/0088-the-reports-of-the-settlement-site-read-copies-that-a-clickhouse-of-their-own-makes-from-postgresql.md), and a copy has to be proven equal to the journal first.
- **E. A checkpoint by transaction id that keeps a total for each day.** It does not depend on the cut-off. The review calls it attractive later: it adds state, and a correction of a past day is harder.

## Decision

B with A-2 and A-3, in the form the review gave them. A-1 is no ground of correctness. C is refused for the one hot row and D for the read model that is missing, as in the design document. E waits, see When to decide again.

### Invariants

The six invariants are in [#679](https://github.com/chrysaor/jaypay-rs/issues/679) under Invariants, and each of the five steps keeps them. The first carries the rest: the journal is the authority, and a checkpoint is derived data that can be thrown away and built again from the journal.

### The checkpoint

A checkpoint is `(W, C, V, generation, algorithm_version)`.

- `W` is the watermark, a transaction id that the checkpoint does not include. It is `pg_snapshot_xmin(pg_current_snapshot())` of the snapshot that read the ledger, and never the highest id seen: an id is given when a transaction first writes and says nothing about when it commits, so a lower id can commit after a higher one, and a rolled back transaction leaves a gap that must not stop `W`.
- `C` is the accounting cut-off, which the checkpoint does not include either. It is the cut-off of the bank day as today, compared with `recorded_at`.
- `V` is the five sums the comparison keeps today, openings, remittances, payouts, the rest and the top-ups held, over the entries with `posting_xid < W AND recorded_at < C`.
- `generation` names the history of the journal. A restore, a logical import or a recovery to a point in time starts a new one, and a watermark is never carried from one history of a database to another.
- `algorithm_version` names the rules that put a line in a category. `held_summed_by_suspense` of decision [0148](../0.19.0/0148-the-hold-and-the-release-of-a-top-up-take-a-key-no-request-id-can-have.md) is such a version with two values.

`posting_xid` is a new nullable `xid8` column of `ledger_entry`, set from `pg_current_xact_id()` in the one transaction that writes an entry and its lines. Step 3 of #679 adds it and gives the rows from before it a documented baseline, not an invented id. The 32 bit `xmin` system column is not used: the review rules it out as a watermark, and the first full id of an old row cannot be read back from it. A sequence of the application is not used: it has the order in which numbers were taken, not the order of the commits, and no snapshot says that everything below one of its numbers has ended.

From a checkpoint `(W0, C0, V0)` to the next, with `W0 <= W1` and `C0 <= C1`, the comparison reads three sets that share no entry, with one classification:

| Set | Entries | Kept |
| --- | --- | --- |
| `A` | `W0 <= posting_xid < W1 AND recorded_at < C1` | Yes |
| `B` | `posting_xid < W0 AND C0 <= recorded_at < C1` | Yes |
| The tail, `C` in the issue | `posting_xid >= W1 AND recorded_at < C1`, visible in the snapshot | No |

`V1 = V0 + sum(A) + sum(B)`. What the day is compared with is `V1 + sum(tail)`. The tail is read for this comparison only and enters a checkpoint when a later `W` passes it. `A` holds the entries that committed late, whatever their `recorded_at`. `B` holds the entries of an early transaction that the cut-off did not admit before. Two boundaries are needed because a transaction id is not the accounting date: an entry dated after `C0` can have an id below `W1`, and a cursor of ids alone would pass it without adding it.

When `W` or `C` would go back, or the generation or the algorithm version differs, the comparison takes an earlier checkpoint that fits or builds one from the journal. It never takes money out of a later total.

### The snapshot

- The lock of the comparison is taken before the snapshot that reads the ledger.
- `W`, `A`, `B`, the tail and the figures in flight come from one snapshot. `W` is never read in a statement of its own.
- The checkpoint and the figures of the comparison it served are written in one transaction.
- That write names the checkpoint it was built on, and succeeds only while that one is still the current one of its generation and algorithm version and is not quarantined. Otherwise nothing is written and the comparison starts again.
- A statement or a transaction that fails writes no checkpoint and moves no watermark. The day is `LEDGER_NOT_READ` as today.

The comparison stays in READ COMMITTED and reads all of it in one statement. The transaction of `compared` in `bank_balance.rs` begins, sets its statement timeout with a `SELECT` and then waits for `pg_advisory_xact_lock`. In REPEATABLE READ the first of those statements would take the snapshot of the whole transaction before the wait, so a comparison that waited would read a ledger older than the checkpoint the other one wrote. The review names the way around it, a session lock taken before the transaction and released reliably, which is one more thing to get right on a connection of a pool. In READ COMMITTED a statement takes its snapshot when it starts, after the lock, and the ledger is already read by one statement today.

### The age of work in flight is not the cursor

`$2` of `LEDGER_SINCE_THE_LAST_SUM`, the cut-off less `IN_FLIGHT_WINDOW`, does two jobs today.

| Where | What it decides | Job | From step 3 |
| --- | --- | --- | --- |
| `entry.recorded_at < $2 AS settled` in `bank`, and `summed_until.max(in_flight_since)` in `compared` | Which lines of `BANK` go into the five kept sums | Cursor | Gone: `posting_xid < W` decides |
| `recent`, then `payouts_not_confirmed` | A `payout:` entry of the last 2 days without its `confirmed:` entry before the cut-off counts as a payout in flight | Business | Stays |
| `recent`, then `debits`, then `remittances_not_sent` | A `remittance-%-decrease` entry of the last 2 days without its `-increase` or `-refund` before the cut-off, its `BANK` lines | Business | Stays |
| `recent`, then `debits`, then `remittances_not_confirmed` | The same entries, their `BANK_TRANSFER_CLEARING` lines without a `confirmed:` entry before the cut-off | Business | Stays |
| `change.requested_at >= $2`, then `top_ups_not_credited` | An `INCREASE` of `wallet_change` of the last 2 days, not of a remittance, without its entry before the cut-off | Business | Stays |

`recharges_held` has no window: it is a sum like the other four.

The four business figures are the bounds within which `compare_balances` explains the gap of a family. An item older than 2 days leaves its bound, and a gap it explained becomes `unexplained` and a `DIFFERENCE_FOUND` that a person reads. Decision [0080](../0.15.0/0080-money-service-compares-the-bank-account-of-the-ledger-with-the-balance-of-the-bank.md) set the 2 days and lists them under what it gave up. #679 does not change that rule: its invariants keep the meaning of the categories, and the review warns that removing the window everywhere changes the business logic. From step 3 the 2 days have a name of their own as a rule of the business, apart from any cursor, and a test fixes what an item older than the window does.

An open payout, remittance or top-up older than 2 days leaves the figures in flight on purpose. The owner decided on 2026-12-15 that an item still open after 2 days is one for a person to look at, so the gap it leaves is a `DIFFERENCE_FOUND` that a person reads.

### A compared day

A compared day is what the journal showed at the snapshot of its comparison. It is not a statement of what had committed by the cut-off: the review notes that a read at a later snapshot is not a snapshot at the time of the commits, and that the second meaning needs a design of its own.

The first result of a day is kept as it was written. An entry that becomes visible later with a `recorded_at` before the cut-off of a compared day changes the total of that day. The comparison that finds it writes a revision of that day beside the first result, with its own figures and the checkpoint it used, and overwrites nothing. A day keeps the checkpoint and the tail of its comparison as evidence, so that a later comparison can tell an entry the day saw from one it did not.

Today `compare` returns at once for a compared day, reads nothing and records nothing, so such an entry changes the day unseen, and with the cursor of decision 0121 it can be in no sum at all. The early return stays for the first result, which is what keeps two instances from writing a day twice. What changes is that the entry always enters the sums through `A`, and that the day it is dated in gets a revision. The trigger of decision 0080 that refuses a change of a finished comparison stays, so a revision is a new row.

A revision opens and closes no difference. The sums are cumulative, so the next compared day carries the entry and opens or closes a difference as today, as with a statement the bank corrected after its day was compared. A revision of a day whose difference a person already resolved raises an alert, so that the person sees the resolution rested on other figures. The owner decided both on 2026-12-15.

### Verification and repair

- A reference query written apart from the incremental one, not a copy of its filters, sums every category for the same `(W, C, generation, algorithm_version)` under one snapshot, with the counts of the entries and the lines. The net balance of `BANK` is not enough: two errors can cancel.
- It runs once a day, and at once after a migration, a change of the algorithm or a mismatch. One instance runs it under a time limit. A run that times out is not a success.
- A checkpoint has a verification state of its own. The names the review proposes are `VERIFIED`, `UNVERIFIED`, `VERIFICATION_FAILED`, `SUM_MISMATCH` and `REBUILD_PENDING`, and step 2 fixes them. They are states of a checkpoint, with their own gauges and alerts, and no value of the outcome of a day: a mismatch of the sums is never `DIFFERENCE_FOUND` and never `LEDGER_NOT_READ`.
- A mismatch quarantines the checkpoint and every one built on it. No day is `AGREES` or `EXPLAINED` on a quarantined checkpoint, and no difference with the bank is closed on a quarantined or an unverified one. A day can be `AGREES` or `EXPLAINED` on an unverified checkpoint, so that a comparison does not wait a day for the verification; closing a difference waits for it. The owner decided this on 2026-12-15. A day compared through the reference query while its checkpoint is quarantined closes no difference either, even when it agrees: while two computations of the ledger differ, which one is wrong is not known, and closing a difference ends it without a person. A person resolves it, or the first day that agrees on verified sums after the repair closes it. The owner decided this on 2026-12-15. While the reference query fits its time limit the comparison uses it instead. When it does not, the day says that the sums of the ledger are not available, not that the bank differs.
- Posting goes on. Stopping it needs evidence that the journal itself is broken, and is a decision of its own.
- The reference query computes a candidate checkpoint by itself. The old and the new sums, the boundaries, the generation, the algorithm version, the times and the reason are kept. An operator approves the candidate before it replaces the quarantined one, in one step that checks the version it replaces, with an audit record. The days it touches are compared again as revisions.
- Nothing changes money of the journal or a statement of the bank to make the two equal.

### Privileges

The journal is append-only by privileges, and no new trigger is added. A `NOLOGIN` role owns the tables, a migration role changes them, and the role the service runs as owns nothing, cannot `SET ROLE` to the owner and has `SELECT` and `INSERT` on the journal, with no `UPDATE`, `DELETE` or `TRUNCATE`. `PUBLIC`, inherited and default privileges are checked, with the credentials of the service and not those of the migration. A correction is a reversing or an adjusting entry.

`INSERT` alone still lets a line be attached to an old entry. Step 4 makes the contract of posting refuse it: one writer, an entry and its lines in one transaction, and a test that tries it. SQL run directly with the credentials of the service can still attach one; that stays a stated limitation, and a boundary that stops it is decided again below.

The service no longer runs its migrations with the account it serves requests with. A run of the same image that migrates and exits does it with the migration role, before the service starts, which changes decision [0005](../0.10.0/0005-postgres-through-sqlx-with-migrations-applied-at-start.md) for money-service in step 4. The role of the service gets `pg_read_all_stats`, so that it still sees the age of the transactions of other roles, which the alerts of step 5 read; it reads statistics and no data. The owner decided these on 2026-12-15.

A `transaction_timeout` is hygiene and comes in a change of its own. Nothing above depends on it, and a prepared transaction is exempt from it.

### Tests

The acceptance tests are the list under Done when in [#679](https://github.com/chrysaor/jaypay-rs/issues/679). The review adds these, which the issue does not name: several entries in one transaction, a payout, remittance or top-up older than the window, a verification that times out or a repair that crashes and keeps the evidence before it, and a restore or a logical import with a checkpoint of the history before. The tests use PostgreSQL with barriers that decide the order, not sleeps.

## What we gave up

- Until step 3 is merged the gap of decision 0121 stays.
- A transaction that stays open, or a prepared one, no longer loses an entry, but it holds `W`. The tail grows and each comparison reads more until it ends. `W` never skips it to be fast again.
- The verification runs once a day, so a wrong sum can stay a day before it is found, and its read grows with the ledger.
- A rebuilt checkpoint waits for a person, and until then the days after it have no final result.
- A compared day is an observation. What had committed by a cut-off is not answered.
- Privileges do not stop an account of the service that was taken over from inserting a line into an old entry or an entry with an invented `posting_xid`. The migration role and a database administrator stay a boundary of trust of their own.
- The comparison reads the writer only. A replica needs a fence on how far it has replayed and on its history.
- The 2 days of work in flight stay as decision 0080 left them, now on purpose.
- The rows from before `posting_xid` never get the id of the transaction that wrote them.

## When to decide again

- When the full read of the verification no longer fits its time limit: totals for each sealed day, a verification of the days that changed, and a rolling audit of the older ones with a stated oldest age, option E.
- When the ledger has a read model, [#218](https://github.com/chrysaor/jaypay-rs/issues/218), option D.
- When repairs of a kept sum alone prove unambiguous: replacing a checkpoint without an approval.
- When the business needs what had committed by a cut-off.
- When a taken over account of the service has to be kept from the journal: a narrow interface for posting or another boundary of the schema.

## Links

- [#679](https://github.com/chrysaor/jaypay-rs/issues/679)
- [#457](https://github.com/chrysaor/jaypay-rs/issues/457)
- [#488](https://github.com/chrysaor/jaypay-rs/issues/488)
- Decision [0080](../0.15.0/0080-money-service-compares-the-bank-account-of-the-ledger-with-the-balance-of-the-bank.md)
- Decision [0121](../0.17.0/0121-the-comparison-of-the-bank-balance-keeps-its-sums-and-reads-what-came-since.md), whose cursor of 2 days this replaces
- Decision [0138](../0.19.0/0138-the-code-of-the-ledger-checks-an-entry-before-it-is-recorded-and-no-function-or-trigger-of-the-database-does.md)
