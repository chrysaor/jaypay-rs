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
