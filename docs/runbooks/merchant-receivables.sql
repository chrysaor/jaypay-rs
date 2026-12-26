WITH evidence AS (
    SELECT merchant_id::text AS merchant_id, entry_key, amount - fee AS share, 0::bigint AS kept
    FROM payment_refund
    WHERE after_payout AND amount > fee
    UNION ALL
    SELECT merchant_id::text, entry_key, 0, offset_kept
    FROM payout_obligation
    WHERE offset_kept > 0
), expected AS (
    SELECT merchant_id, entry_key, sum(share) AS share, sum(kept) AS kept, count(*) AS records
    FROM evidence
    GROUP BY merchant_id, entry_key
), posted AS (
    SELECT account_owner AS merchant_id, entry_key,
           sum(amount) FILTER (WHERE currency = 'KRW') AS amount,
           count(*) AS lines
    FROM ledger_line
    WHERE account_type = 'MERCHANT_RECEIVABLES'
    GROUP BY account_owner, entry_key
)
SELECT merchant_id,
       coalesce(sum(share), 0)::bigint AS refund_shares,
       coalesce(sum(kept), 0)::bigint AS posted_offsets,
       coalesce(sum(amount), 0)::bigint AS receivable,
       count(*) FILTER (WHERE records IS DISTINCT FROM 1 OR lines IS DISTINCT FROM 1
                           OR amount IS DISTINCT FROM share - kept) AS unmatched_entries
FROM expected FULL JOIN posted USING (merchant_id, entry_key)
GROUP BY merchant_id
ORDER BY merchant_id;
