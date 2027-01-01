SET LOCAL lock_timeout = '5s';

DO $$
BEGIN
    IF NOT EXISTS (SELECT FROM old_top_up_copy WHERE certified_at IS NOT NULL) THEN
        RAISE EXCEPTION 'OLD_TOP_UPS_NOT_CERTIFIED: the copy of the top-ups that money-service started was not certified, so no table was dropped, see docs/runbooks/wallet-top-ups.md';
    END IF;
END;
$$;

DROP TABLE old_top_up_copy, handover_comparison;
