SET LOCAL lock_timeout = '5s';

ALTER TABLE payout_batch_wait DROP CONSTRAINT payout_batch_wait_reason_check;
ALTER TABLE payout_batch_wait ADD CONSTRAINT payout_batch_wait_reason_check CHECK (reason IN (
    'HELD_BY_EVIDENCE', 'LAST_BATCH_UNFINISHED', 'OF_ANOTHER_INCARNATION', 'TOO_MANY_PAYMENTS',
    'NEW_ACCOUNT_NEEDED', 'OWES_MORE', 'LIMIT_NOT_APPROVED', 'OVER_THE_MAXIMUM'
));

ALTER TABLE payout_batch_evidence
    ADD COLUMN return_request_id text CHECK (btrim(return_request_id) <> ''),
    ADD CONSTRAINT payout_batch_evidence_names_the_request_of_a_return
        CHECK ((kind = 'RETURN') = (return_request_id IS NOT NULL));

CREATE INDEX payout_batch_evidence_request_of_a_return ON payout_batch_evidence (return_request_id)
    WHERE return_request_id IS NOT NULL;
