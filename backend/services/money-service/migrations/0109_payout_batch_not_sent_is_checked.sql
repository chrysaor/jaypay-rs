SET LOCAL lock_timeout = '5s';

ALTER TABLE payout_batch VALIDATE CONSTRAINT payout_batch_closed_as_check;

ALTER TABLE payout_batch_evidence
    VALIDATE CONSTRAINT payout_batch_evidence_kind_check,
    VALIDATE CONSTRAINT payout_batch_evidence_told_kind_check,
    VALIDATE CONSTRAINT payout_batch_evidence_names_what_the_bank_booked,
    VALIDATE CONSTRAINT payout_batch_evidence_names_what_contradicted;

ALTER TABLE payout_batch_hold_release VALIDATE CONSTRAINT payout_batch_hold_release_closed_as_check;
