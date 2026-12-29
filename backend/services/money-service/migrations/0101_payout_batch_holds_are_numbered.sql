SET LOCAL lock_timeout = '5s';

ALTER TABLE payout_batch_evidence
    VALIDATE CONSTRAINT payout_batch_evidence_ended_because_check,
    VALIDATE CONSTRAINT payout_batch_evidence_ends_only_a_hold,
    VALIDATE CONSTRAINT payout_batch_evidence_is_released_only_from_what_the_bank_said,
    VALIDATE CONSTRAINT payout_batch_evidence_names_the_release_that_ended_it,
    VALIDATE CONSTRAINT payout_batch_evidence_numbers_its_holds,
    VALIDATE CONSTRAINT payout_batch_evidence_names_the_hold_of_banking;
