SET LOCAL lock_timeout = '5s';

DO $$
BEGIN
    IF EXISTS (SELECT FROM payout_movement_delivery
               WHERE (acknowledged_at IS NULL AND hold_acknowledged_at IS NULL)
                  OR (hold_queued_at IS NOT NULL AND hold_acknowledged_at IS NULL)
                  OR (return_number IS NOT NULL AND return_acknowledged_at IS NULL))
        OR EXISTS (SELECT FROM payout_cancellation_delivery
                   WHERE (acknowledged_at IS NULL AND hold_acknowledged_at IS NULL)
                      OR (hold_queued_at IS NOT NULL AND hold_acknowledged_at IS NULL)) THEN
        RAISE EXCEPTION 'OLD_PAYOUT_EVIDENCE_NOT_TOLD: the ledger did not take an answer of the bank about a payout of one payment, so no table was dropped, see docs/runbooks/old-payouts-before-0-23-0.md';
    END IF;
END;
$$;

DROP TABLE
    payout_cancellation_delivery,
    payout_movement_delivery,
    payout_evidence_case,
    old_payout_sender_closure;
