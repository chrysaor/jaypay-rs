SET LOCAL lock_timeout = '5s';

CREATE INDEX payout_batch_draft_listed ON payout_batch_draft (batch_id) WHERE emptied_at IS NULL;
CREATE INDEX payout_batch_draft_stopped ON payout_batch_draft (batch_id) WHERE stopped_at IS NOT NULL;
CREATE INDEX payout_batch_evidence_returned ON payout_batch_evidence (batch_id) WHERE kind = 'RETURN';
