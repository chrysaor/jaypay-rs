SET LOCAL lock_timeout = '5s';

ALTER TABLE old_payout_handover
    DROP CONSTRAINT old_payout_handover_sent_check,
    ADD CONSTRAINT old_payout_handover_sent_check
        CHECK (sent > 0 OR (sent = 0 AND cardinality(attempts) = 0));
