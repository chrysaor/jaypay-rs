SET LOCAL lock_timeout = '5s';

ALTER TABLE payout_batch_evidence
    VALIDATE CONSTRAINT payout_batch_evidence_cancel_is_told_by_a_hold_of_banking;

ALTER TABLE payout_batch_hold_release
    VALIDATE CONSTRAINT payout_batch_hold_release_closes_only_as_cancelled,
    VALIDATE CONSTRAINT payout_batch_hold_release_closes_what_is_open;
