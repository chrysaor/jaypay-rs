-- no-transaction
CREATE INDEX CONCURRENTLY IF NOT EXISTS payout_obligation_for_a_batch ON payout_obligation (merchant_id)
    WHERE for_batch AND sent > 0;
