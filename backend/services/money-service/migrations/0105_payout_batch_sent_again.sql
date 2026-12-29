SET LOCAL lock_timeout = '5s';

ALTER TABLE payout_batch_item ADD COLUMN sent_again boolean NOT NULL DEFAULT false;

UPDATE payout_batch_item item SET released_at = clock_timestamp()
FROM payout_batch_work work
WHERE work.batch_id = item.batch_id AND work.kind = 'REVERSAL'
  AND item.payment_id <= work.through_payment_id AND item.released_at IS NULL;

ALTER TABLE payout_batch_draft
    ADD COLUMN account_current_since timestamptz,
    DROP CONSTRAINT payout_batch_draft_dropped_because_check,
    ADD CONSTRAINT payout_batch_draft_dropped_because_check CHECK (dropped_because IN (
        'DAY_PASSED', 'BLOCKED', 'HELD_BY_EVIDENCE', 'LAST_BATCH_UNFINISHED', 'OF_ANOTHER_INCARNATION',
        'TOO_MANY_PAYMENTS', 'RETURN_NOT_ON_THE_STATEMENT', 'NEW_ACCOUNT_NEEDED', 'OWES_MORE',
        'LIMIT_NOT_APPROVED', 'OVER_THE_MAXIMUM'
    )) NOT VALID;

ALTER TABLE payout_batch_wait DROP CONSTRAINT payout_batch_wait_reason_check;
ALTER TABLE payout_batch_wait ADD CONSTRAINT payout_batch_wait_reason_check CHECK (reason IN (
    'DRAFT_STOPPED', 'HELD_BY_EVIDENCE', 'LAST_BATCH_UNFINISHED', 'OF_ANOTHER_INCARNATION', 'TOO_MANY_PAYMENTS',
    'RETURN_NOT_ON_THE_STATEMENT', 'NEW_ACCOUNT_NEEDED', 'OWES_MORE', 'LIMIT_NOT_APPROVED', 'OVER_THE_MAXIMUM'
));
