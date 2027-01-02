# 0342. The ledger is verified from a kept sum and what came in since, and each day is sealed once

## Release

0.24.0 (unreleased)

## Status

accepted. The owner approved the design of [#689](https://github.com/chrysaor/jaypay-rs/issues/689) and its four recommendations on 2027-01-02. Steps 1 to 4 are built: the tables, the sum that is built, moved and compared, and its daily seal. Step 5 measured them. **No decision rests on the sum yet**: every reading still reads the whole ledger and decides as before. What follows lists the steps that are not built.

## Context

Every reading of the ledger reads all of it, and a payout waits for one. On the measured machine ten million entries take 20 to 27 seconds ([load.md](../load.md)), and the reading before a payout has 8, so past three to four million entries no payout would leave. [0339](0339-a-round-opens-at-the-end-of-a-clean-reading-less-what-the-reading-saw-and-nothing-holds-the-payouts-while-it-reads.md) left that open. The service can only insert into `ledger_entry` and `ledger_line`, and each row keeps the id of its transaction ([0181](archive/0.21.0/0181-every-ledger-row-carries-the-id-of-the-transaction-that-posted-it.md)), so what was summed below a boundary of that id does not change under the service. `wallet`, `account_balance` and `ledger_hold` are updated, so following the new lines alone does not verify them.

## Options

| | What | What it keeps and costs |
|---|---|---|
| A | Keep the totals of each account type and currency, and compare the wallets and merchants as one total. | The smallest. A line of one merchant booked to the balance of another is no longer found, and no reading names the merchant to stop ([0171](archive/0.21.0/0171-a-reconciliation-of-the-ledger-names-the-scope-of-what-differs.md)). |
| B | A, and sum the journal of each account that was touched again. | No table with a row for each account. A merchant with many entries, and the open clearing items, are summed from the start at every reading, so the time grows with the ledger again. |
| C | A, and keep a sum for each account beside it, made from the journal only. | Every check costs what came in and the number of accounts. Three tables, one of them updated, which needs a verification of its own. |
| D | A sum for each day with revisions, days marked as changed and a rolling verification of the old ones, as the review of 2026-12-15 asked. | A report for each day. The most states, a late commit changes an old day, and no decision reads a date. |

## Decision

Option C.

1. **The boundary is a transaction id, not a date.** A kept sum holds every line below the `pg_snapshot_xmin` of its reading, and every line from before 0.21.0 without an id. A reading adds the visible lines from there on, in one snapshot. A late commit is therefore counted once.
2. **Four answers of the owner.** A sum for each account is kept. The seal compares every wallet with its kept sum, without reading the ledger. Without a usable sum the reading tries the whole ledger within the limits of today, and a person starts a longer one when that does not end. A sum not verified for 48 hours is not used.
3. **A sum moves only over a clean journal.** A finding inside the journal keeps it where it is. A wallet or a balance row that differs does not.
4. **Once a day** another statement counts what came in since the last seal and compares it with the kept sum. A wrong sum is thrown away and built again from the ledger, and nothing repairs it. A sealed day is not opened again: a correction is an entry of today.
5. **A sum belongs to one database.** Another incarnation, system identifier, timeline or version of the algorithm, or a boundary above that of the snapshot, makes it unusable.
6. **No new state, alert or switch**, and the version of the algorithm stays 3, so 0.23.0 reads beside it. The rule of the round of 0339 and [0340](0340-a-hold-of-0-23-0-ends-where-a-round-opens-and-a-reading-that-did-not-end-takes-no-lock-of-the-control.md) does not change.

Option E of [0162](archive/0.20.0/0162-the-comparison-of-the-bank-balance-keeps-a-checkpoint-by-transaction-id-and-a-second-query-verifies-it.md), a total for each sealed day with a rolling audit of the older ones, is **not chosen** for the ledger. The checkpoint of the bank balance is not touched and not used here.

### The schema

Migrations `0123` to `0125` of `money`:

| What | Holds | The service may |
|---|---|---|
| `ledger_kept_sum` | One kept sum for each row, built on the one before. A root has neither `built_on_kept_sum_id` nor `root_kept_sum_id`, and alone names the database it was built in. The boundary is the `snapshot_xmin` of its reading | select, insert |
| `ledger_account_sum` | The sum of each account up to the newest kept sum, without a row for zero | select, insert, update, delete |
| `ledger_seal` | One row for each seal: the two sums it lies between, the day as a label and whether both counts agree | select, insert |
| `ledger_reconciliation_total` | `kept_total` and `kept_lines`: the part of each total below the boundary, written by the commit that keeps the reading. They count only when a kept sum names that reading | as before, no update |
| `ledger_reconciliation_run` | `built_on_kept_sum_id`, `increment_lines`, `tail_lines`, `sums_agree` | as before |
| Index `ledger_line_posting_xid` | The lines by their own id, so a line added later to an old entry is counted too | |

Two unique constraints decide between instances: one sum is built on another once, and one root has one seal that agrees for a day and a way of checking. A check that does not agree is always kept, also after one that did. A third allows one sum for each reading, because the totals of a sum are in the rows of its reading. The tables start empty, and no statement reads or fills a large table under an exclusive lock. 0.23.0 names the columns it writes and runs on the schema.

The boundary has no column of its own. `snapshot_xmin` is the same 64-bit number as a `bigint`, which an id reaches after 2^63 transactions, and is compared as `xid8` so that the index serves. A run is not deleted: the service has no right to, and the sum refers to it. The service may update a run, which no statement does after it ended, so the boundary is kept less strictly than a row of `ledger_kept_sum`. The seal finds a boundary that was changed.

### How the sum is built, moved and compared

- **Beside the whole reading, and after it.** The sum is read in the snapshot of the whole reading once that has its result, so a statement that fails or a time that runs out there changes neither the result nor what is kept. Two seconds of what is left stay for keeping the reading. Of the rest, the scheduled reading gives the sum at most half and one that was asked for a quarter, and with less than that no sum is read. `sums_agree` then stays empty, and a warning names a failure.
- **The scheduled reading compares and moves.** It makes the same reading from the kept sum, the increment and the tail, and compares every part of the two. A reading that was asked for compares nothing. When no sum serves, either of them writes a root, after its own result is kept, and the answer to a request does not wait for it.
- **When the two differ**, the log names the parts that do, `sums_agree` is false, and a row of `ledger_seal` with `FULL_READING` and `agrees = false` ends the use of that root. The run alone says so too, because the instance may die before it writes the seal. The next whole reading over a clean journal writes a new root.
- **Nothing moves over half an entry.** Besides the findings of the journal, each entry has to add up to zero below the new boundary alone. A line added later to an old entry can lie on either side of it.
- **One transaction writes a sum and its accounts**, after the reading is kept and without the row of the control. It takes an advisory lock or gives up, and gives up when the newest sum is not the one its reading saw. So a late instance adds nothing to accounts that another one filled. It gets 60 seconds. The longest root took 18 and the longest move 23 ([measured](#what-step-5-measured)).
- `built_on_kept_sum_id` of a run names the sum it was compared with.
- **Each statement over the sum is planned for its own values.** PostgreSQL would otherwise keep one plan for an increment of half an hour and one of several days, and that plan can read the whole ledger.

### How a day is sealed

- **After the scheduled reading kept its result and moved the sum**, it seals the day when the current root has no `DAY_RECOUNT` row that agrees for today. Today is the date of the clock of the database in the business time zone, and the rows of the database alone say whether a seal is due. A reading that was asked for seals nothing.
- **The seal compares four parts.** The totals and the lines of each type and currency, and the number of entries, that came in between the sum of the last seal, or the root, and the newest sum. It selects them by the id of the entry, while a move selects lines by their own id. Then the account sums against the kept totals, and every wallet against its account sum with the lines since. It reads the ledger of that interval and of the tail only.
- **When all agree**, one row with `agrees = true`. Days without a seal are in the interval of the next one and get no row of their own. A root is sealed on its first day too, over an empty interval.
- **When one differs**, one row with `agrees = false`, and the log names the parts with their numbers. The root is not used again, and the next whole reading over a clean journal writes a new one.
- **A wallet that differs throws the sum away too**, although the wallet may be wrong and not the sum. The seal cannot tell which, and the whole reading that follows can: it names the wallet as a finding, which decides the result. An agreeing seal would keep the difference from every later reading once the sum decides. While the wallet stays wrong, each scheduled reading builds a root and its seal does not agree.
- **One instance seals.** It takes the advisory lock of the moves or gives up, and looks for the row of the day after it has the lock, so two instances write one row also when it does not agree. It locks no row of the control.
- **A seal that fails or runs out of its 60 seconds** writes nothing and logs a warning, and the next scheduled reading tries again. The longest seal measured took 7. Meanwhile no sum is moved and no root is written.

**A sum serves for 48 hours** after its root was written, or after the newest sum that a seal agreed to was written, by the clock of the database. The time of the seal does not count: a seal of a sum that has not moved checks an empty interval and proves nothing new. After that it is as if there were none: the next reading over a clean journal writes a new root, and an old sum is not sealed after the fact.

Two differences between the ways are known:

| Difference | What the comparison does |
|---|---|
| The age of an item that was settled and opened again. The whole reading counts from the first line of its owner, the sum from the last time it left zero | The number of items has to be the same, and the age from the sum may be lower, never higher |
| Two wallets without entries that change by amounts that cancel. The whole reading finds them and the sum does not | They differ, and the sum is thrown away, as it is by a seal that finds them first |

The design sums an account that differs again from the ledger before it is reported. The comparison with the whole reading does that for every account now, so this comes with step 6.

### What step 5 measured

Up to ten million entries on one machine, with the numbers and what was left out in [load.md](../load.md#the-kept-sum-of-a-large-ledger-measured-on-2027-01-02):

- **From the sum, a reading over half an hour takes about 0.5 seconds at every size**, where the whole ledger takes 2, 12 and 20. It is a total of statements, because no reading works from the sum alone yet. A day of 864,000 entries takes 4 to 5 seconds, and one of 4,320,000 takes 11 to 17, more than the 8 of a reading before a payout.
- **The comparison did not fit in the 25 seconds at ten million entries**, and at five million not after a day without a move. Such a sum is not compared and does not move.
- **A root that did not move was not given up after 48 hours.** Each day sealed the empty interval from the root to itself, which agreed and confirmed the root again, while the increment grew.
- **Two statements could read the whole ledger.** The check for half an entry before a move did at every size, 2.4 seconds at ten million. The count of the new entries did after a connection read a large increment several times, 3.2 seconds in place of 0.13.
- Every root, move and seal ended within its 60 seconds.

The three faults were mended after the measurement ([retrospective](../retrospectives/2027-01-02-a-sum-that-stood-still-was-confirmed-each-day.md)), and it was run again. At ten million entries the comparison of half an hour takes 0.5 seconds in place of 2.9 and fits, so the sum moves. After a day without a move it still does not fit there: the sum stands still until the 48 hours end, and the next whole reading builds a new root. Steps 6 and 7 end that, because the whole ledger is then not read first.

### Not built yet

| Step | What |
|---|---|
| 6, 7 | The reading before a payout, then the one of every 30 minutes, uses the sum. The owner confirms each merge. One difference between the two ways stops both until its cause is found |

## What we gave up

These ways to miss a difference do not exist today and begin with steps 6 and 7:

- **A row below the boundary that is changed with the rights of an administrator, or by a wrong restore, is found by no automatic check.** Today a reading finds it within 30 minutes when it breaks a balance. The service cannot do it. A person reads the whole ledger after a restore and on suspicion, and a migration that changes rows of the journal has to throw the sum away.
- A sum that a defect made wrong can hide a difference until the seal, within a day, or 48 hours when the seal is late. The limit of a round and the 300 seconds bound what leaves until then.
- Two wallets without entries that change by amounts that cancel are found by the seal and no longer within 30 minutes. Payouts do not rest on a wallet, and every reading compares every merchant.
- A sum and an account sum that are wrong by the same amount as the balance beside them are found by the seal only.
- Two account sums of one type other than `WALLET` that are wrong by amounts that cancel are not found by the seal, which compares the wallets one by one and the other types as totals. Every reading compares each merchant with its balance row. For the open clearing items only their number and their age rest on it.

Also:

- A transaction that stays open holds the boundary, also one in another database of the same server. The answer stays right, and the reading gets slower.
- Each line of the ledger writes one index more. It takes 20 bytes a line, and an entry took 1 to 4 per cent longer in the database, which did not show in the rate.
- While steps 3 to 5 run, the schedule reads both ways and takes longer than today.

## When to decide again

- When the two ways differ once in step 3, or a seal does not agree without a planted fault.
- When the day no longer fits the time limit of its seal: seal more often.
- When a report or a comparison needs the ledger by date: a read model of its own, not this sum.
- When the service gets a right to change the journal.

## Links

- [#689](https://github.com/chrysaor/jaypay-rs/issues/689), [#679](https://github.com/chrysaor/jaypay-rs/issues/679), [#735](https://github.com/chrysaor/jaypay-rs/issues/735), [#1262](https://github.com/chrysaor/jaypay-rs/issues/1262)
- [0183](archive/0.21.0/0183-the-checkpoint-of-the-bank-balance-is-verified-at-its-own-boundary-and-lines-added-later-are-findings.md)
- `backend/services/money-service/tests/kept_sum_moves.rs`, `tests/kept_sum_moves/seals.rs`, `tests/kept_sums.rs`, `tests/reconciliation_as_0_23_0.rs`
