SELECT merchant_id, refund_shares, posted_offsets, receivable, unmatched_entries, collected, written_off
FROM merchant_receivable_check
ORDER BY merchant_id;
