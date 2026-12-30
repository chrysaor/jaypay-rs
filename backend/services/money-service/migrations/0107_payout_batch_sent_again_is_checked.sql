SET LOCAL lock_timeout = '5s';

ALTER TABLE payout_batch_draft VALIDATE CONSTRAINT payout_batch_draft_dropped_because_check;
