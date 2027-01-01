# 0334. Each table of payment-service has one boundary that writes it, and a test reads the SQL

## Release

0.24.0 (unreleased)

## Status

accepted

## Context

payment-service holds payments, merchants and settlement in one service, on one database and often in one transaction. [#483](https://github.com/chrysaor/jaypay-rs/issues/483) keeps it one service and separates the three inside it. Any file could write any table: the SQL is text, and the visibility of Rust does not see it. The source has 125 statements that write, and nine of them wrote what another boundary owns or belonged to no boundary when the owners were listed.

The table `payment` holds facts of two boundaries. `payment_status`, the amounts and the refunds say what the customer did. Ten columns, such as `payout_owed` and `settlement_hold`, say how far the payout is. Both change at different times and by different code, see [0331](0331-the-payment-of-the-customer-and-the-payout-of-the-merchant-are-read-apart.md).

## Options

For the table `payment`:

- Move the progress of the payout to a table of its own. 0.23.0 reads and writes the columns and must run on the schema 0.24.0 leaves, so 0.24.0 would write both places for a release, every read would gain a join, and refunds and payouts would need a new order of locks where they have one row today.
- Give each column an owner and leave the schema.

For keeping the boundaries:

- Visibility and modules alone. They hold for functions and not for a statement in a string.
- A database role for each boundary with rights on columns. The boundaries share a pool and transactions, so they share the role. This is the means for the day a service leaves.
- Triggers. The rules of this service are in its code.
- A test that reads the SQL in the source.

## Decision

The owner of a table is the boundary whose code writes it today. A boundary is a set of files, because settlement already writes its tables from several. `payment` and `merchant` are owned column by column, and a new or a removed row counts as a column. The list is in `backend/services/payment-service/tests/architecture.rs` and nowhere else.

| Boundary | Owns |
| --- | --- |
| Payment | The payments but for the progress of their payout, the checkout sessions, the refunds and their controls |
| Merchant | The record, the admission, the terms, the keys, the first payout account and the webhooks |
| Settlement | The batches, the authority and the permits, the reconciliation of merchants, the exports, the progress of the payout in `payment` and `merchant.negative_balance_since` |
| Check against the ledger | The tables `payment_ledger_*` |

Every boundary adds to `review_action` and none changes it. Six tables are written by shared libraries only, and six by nobody.

The test expands the macros and `concat!`, reads every string, and takes each `INSERT`, `UPDATE`, `DELETE` and `TRUNCATE`, also in a common table expression and after `ON CONFLICT`. It fails for:

- a write of a table or column the boundary of the file does not own,
- a table or a column of a split table that the migrations leave and the list does not name, and the reverse,
- a write it cannot read whole, such as one without a list of columns or with a name that is put in at run time,
- a `MERGE` or a `COPY` into a table. Both write columns of their own, and no statement here uses one,
- `AssertSqlSafe` with anything but a `format!` that puts in constants by their name,
- a macro that holds text and has more than one rule, because the test does not choose between rules as the compiler does.

### The statements left to cross

Five are listed with their file and their text. A sixth fails the test, and so does one that is listed and gone.

Four more were in the file of the refunds. Three wrote the progress of a payout in `payment`, and they are functions of settlement now, which a refund calls with its own transaction. The fourth marked `merchant.negative_balance_since` when the negative balances are read, and that read belongs to settlement now. The mark `refund.after_payout` stays a write of the refunds, in the same transaction and after the quote is dropped.

| Statement | Why it stays |
| --- | --- |
| Two of settlement that set `payment_status` to `SETTLED` | The word marks a payout and the customer reads `PAID` and `SETTLED` alike. A function of the payments would have to know when a payout is complete, and 0.23.0 reads the word. No other statement may write it out |
| One of settlement that adds to `payment_ledger_late_payout` | It is one statement with the quote, so no payout starts that the check does not know |
| Two that fill `public_id` of `payment` and `refund` | One job fills both and belongs to neither boundary |

## What we gave up

The test is there for a mistake, not for a person who hides a write. It reads text and not what runs. Where it cannot follow a form it refuses the form, and it is not taught to follow more of them than the source uses. It does not see:

- a status that is bound as a parameter, such as `payment_status = $2`,
- who calls a function or runs a constant of another boundary. The refunds call three functions of settlement that write the progress of a payout. Another test holds that the stores of the payouts, the batches and the exports name nothing of the store of the refunds,
- reads and locks. Settlement still joins the tables of the others, and a refund and a payout still take turns on the row of the payment,
- a piece without a word that writes, such as `", b = 2"`, added at run time. sqlx asks for `AssertSqlSafe` there, and the test refuses one it cannot follow,
- the SQL of the migrations and of the shared libraries, and a person at the database.

The reader of the SQL is some 900 lines of test code that this service keeps. It fails on what it does not know, so a new way of writing SQL can need a change there first.

`payment` keeps two owners in one row, so a service that leaves has to divide the table then.

## When to decide again

When a boundary leaves the service, when 0.23.0 no longer has to run on the schema and the reads of a payout go through one place, or when a write is needed that the test cannot read.

## Links

- [#483](https://github.com/chrysaor/jaypay-rs/issues/483)
- `backend/services/payment-service/tests/architecture.rs` and `tests/support/written.rs`
