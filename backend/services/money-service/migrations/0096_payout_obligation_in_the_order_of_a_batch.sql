-- no-transaction
CREATE UNIQUE INDEX CONCURRENTLY IF NOT EXISTS payout_obligation_in_the_order_of_a_batch
    ON payout_obligation (merchant_id, batch_order) WHERE for_batch AND sent > 0;
