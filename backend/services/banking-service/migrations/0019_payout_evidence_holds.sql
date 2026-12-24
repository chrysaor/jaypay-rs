SET LOCAL lock_timeout = '5s';

ALTER TABLE payout_movement_delivery
    ADD COLUMN hold_queued_at timestamptz,
    ADD COLUMN hold_acknowledged_at timestamptz;

CREATE INDEX payout_evidence_hold_due ON payout_movement_delivery (due_at, attempt_key)
    WHERE state = 'HELD' AND hold_queued_at IS NOT NULL AND hold_acknowledged_at IS NULL;
