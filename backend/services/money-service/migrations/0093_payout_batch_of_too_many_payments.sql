SET LOCAL lock_timeout = '5s';

ALTER TABLE payout_batch_wait DROP CONSTRAINT payout_batch_wait_reason_check;
ALTER TABLE payout_batch_wait ADD CONSTRAINT payout_batch_wait_reason_check CHECK (reason IN (
    'HELD_BY_EVIDENCE', 'OF_ANOTHER_INCARNATION', 'TOO_MANY_PAYMENTS', 'NEW_ACCOUNT_NEEDED', 'OWES_MORE',
    'LIMIT_NOT_APPROVED', 'OVER_THE_MAXIMUM'
));
