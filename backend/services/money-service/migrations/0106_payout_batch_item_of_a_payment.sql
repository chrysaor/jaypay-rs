-- no-transaction
CREATE INDEX CONCURRENTLY IF NOT EXISTS payout_batch_item_of_a_payment ON payout_batch_item (payment_id, batch_id);
