WITH requested AS (
    SELECT $1::date AS day, $2::text AS account, $3::text AS currency
), verified AS (
    SELECT s.day, s.revision, s.opening_balance, s.closing_balance
    FROM requested q
    JOIN bank_statement_in_force s ON s.day IN (q.day - 1, q.day)
    JOIN bank_statement_run r ON r.day = s.day AND r.revision = s.revision
    WHERE r.reconciled_at IS NOT NULL AND q.currency = 'KRW'
      AND btrim(q.account) <> '' AND s.account = q.account
)
SELECT prior.revision AS previous_revision, today.revision AS target_revision,
       CASE WHEN prior.revision IS NULL OR today.revision IS NULL THEN 'INCOMPLETE'
            WHEN prior.closing_balance = today.opening_balance THEN 'CONTINUOUS'
            ELSE 'MISMATCH'
       END AS status
FROM requested q
LEFT JOIN verified prior ON prior.day = q.day - 1
LEFT JOIN verified today ON today.day = q.day;
