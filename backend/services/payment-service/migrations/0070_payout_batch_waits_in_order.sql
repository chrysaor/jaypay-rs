SET LOCAL lock_timeout = '5s';

CREATE INDEX payout_batch_wait_oldest_first ON payout_batch_wait (since, merchant_id);
CREATE INDEX payout_batch_wait_of_the_stuck ON payout_batch_wait (since, merchant_id)
    WHERE reason <> 'BATCH_BEING_MADE';
