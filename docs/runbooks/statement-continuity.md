# Bank statement continuity

Use this check to compare the previous day's closing balance with the opening balance of a saved bank statement. It reads the revisions in force for the requested day and the preceding calendar day from the same database snapshot. Each day must have a completed reconciliation run that points to its revision in force.

## Run the check

Use an authorized connection to the banking-service PostgreSQL database. Use a read-only transaction and a role restricted to the required reads on `bank_statement_in_force` and `bank_statement_run`. Load the SQL file and bind its parameters through the database driver. [Statement continuity query](../../backend/services/banking-service/queries/statement-continuity.sql)

| Parameter | Value |
| --- | --- |
| `$1` | Target statement date in the Seoul business calendar, as a PostgreSQL date |
| `$2` | Expected bank account, as text. Bind it privately and keep the value out of SQL literals and logs. |
| `$3` | `KRW`, the currency assumed by the current statement schema |

## Read the result

The query returns one row with `previous_revision`, `target_revision` and `status`. A null revision means the corresponding day lacked eligible evidence for this check.

| Status | Meaning |
| --- | --- |
| `CONTINUOUS` | Both revisions are eligible and the previous close equals the target opening. |
| `MISMATCH` | Both revisions are eligible and the balances differ. Compare the two numbered revisions with the bank's source statements before relying on either balance. |
| `INCOMPLETE` | At least one day lacks an eligible revision for the supplied account and currency. Check the statement and its reconciliation run for each day. A gap cannot establish continuity. |

An empty day can establish continuity when both days have eligible statements. After a correction to day D, run the check with D and D plus one day as separate target dates. This checks the links on both sides of the corrected day.

The result covers one pair of saved revisions. The first saved day needs a trusted prior close to establish a starting balance. The schema assumes KRW and stores no independent currency evidence. The query performs reads only and can be used during an investigation without changing reconciliation or payment processing.

## When the bank disagrees with what is kept

`BankStatementDisagreementsOpen` means that the list or a statement of the bank contradicts what banking-service keeps, and that at least one such answer was open at every moment of the last 90 minutes. It need not be the same one. Nothing kept was replaced. Read the open rows with a read-only role on `bank_statement_disagreement`:

```sql
SELECT day, said_by, kind, said_document, said_sequence, said_closing_balance, encode(said_digest, 'hex') AS said_digest,
       held_day, held_document, held_sequence, held_closing_balance, encode(held_digest, 'hex') AS held_digest,
       disagreeing_since, first_seen_at, last_seen_at, times_seen
FROM bank_statement_disagreement WHERE resolved_at IS NULL ORDER BY day, said_by;
```

The `said` columns are what the bank said last and are empty when its list left the day out. The `held` columns are what it is compared with.

| `kind` | What the bank did | What to ask the bank |
| --- | --- | --- |
| `LIST_WITHOUT_OUR_STATEMENT` | Its list leaves out the statement it gave us, or names only an older one | Whether it issued the held document, and why the list does not name it |
| `LIST_TAKES_BACK` | Its list leaves out, lowers or changes what it listed before | Which of the two documents stands |
| `STATEMENT_IS_OLDER` | It answers a statement older than one it listed or gave before | To answer with the newest document |
| `ONE_ISSUE_TWO_CONTENTS` | It gives one document or one number with two contents | Which content is right, and to issue the right one under a new number |

banking-service asks the bank about such a day again a minute after the first time, then after a wait that grows with how long it has disagreed, up to an hour. The row is resolved by itself once the bank gives an answer that agrees or is newer. There is no action to close it by hand, and nothing in the table has to be changed. Until then `GET /banking/statement-reconciliation/issues` names the day in `disagreements` and not in `issues`, and so the `held_day`. When the same side contradicts in another way, the row ends with `resolution` `SAID_OTHERWISE` and a new one opens with the same `disagreeing_since`. A row a right answer ended has `AGREES`.

The comparison of the balances goes on with the statement that is kept. If the bank says that the other content is right, compare the two closing balances: until the bank issues the day under a new number, a difference of the balances of that day and the next ones can come from the kept statement.
