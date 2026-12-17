ALTER TABLE payout_stop ADD COLUMN run_id bigint;
ALTER TABLE payout_stop ADD COLUMN lift_run_id bigint;
ALTER TABLE payout_stop ADD COLUMN latest_run_id bigint;

ALTER TABLE payout_stop ADD CONSTRAINT payout_stop_run_id_positive
    CHECK (run_id IS NULL OR run_id > 0);

ALTER TABLE payout_stop ADD CONSTRAINT payout_stop_lift_run_id_positive
    CHECK (lift_run_id IS NULL OR lift_run_id > 0);

ALTER TABLE payout_stop ADD CONSTRAINT payout_stop_latest_run_id_after_run_id
    CHECK (latest_run_id IS NULL OR (latest_run_id > 0 AND (run_id IS NULL OR latest_run_id > run_id)));

ALTER TABLE payout_stop ADD CONSTRAINT payout_stop_latest_run_id_of_the_ledger
    CHECK (latest_run_id IS NULL OR cause = 'LEDGER_DOES_NOT_RECONCILE');

ALTER TABLE payout_stop ADD CONSTRAINT payout_stop_lift_run_id_after_every_mismatch
    CHECK (
        lift_run_id IS NULL
        OR ((run_id IS NULL OR lift_run_id > run_id)
            AND (latest_run_id IS NULL OR lift_run_id > latest_run_id))
    );

ALTER TABLE payout_stop ADD CONSTRAINT payout_stop_in_force_has_no_lift_run
    CHECK (lifted_at IS NOT NULL OR lift_run_id IS NULL);

ALTER TABLE payout_stop ADD CONSTRAINT payout_stop_ledger_lift_requires_evidence
    CHECK (
        cause <> 'LEDGER_DOES_NOT_RECONCILE'
        OR lifted_at IS NULL
        OR (lift_run_id IS NOT NULL AND lift_run_id > 0)
    ) NOT VALID;

CREATE OR REPLACE FUNCTION payout_stop_is_kept() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        RAISE EXCEPTION 'A row of payout_stop is not deleted';
    END IF;
    IF OLD.lifted_at IS NOT NULL
        OR NEW.stop_id IS DISTINCT FROM OLD.stop_id
        OR NEW.stopped_at IS DISTINCT FROM OLD.stopped_at
        OR NEW.reason IS DISTINCT FROM OLD.reason
        OR NEW.cause IS DISTINCT FROM OLD.cause
        OR NEW.merchant_id IS DISTINCT FROM OLD.merchant_id
        OR NEW.stopped_by IS DISTINCT FROM OLD.stopped_by
        OR NEW.reason_code IS DISTINCT FROM OLD.reason_code
        OR NEW.reference IS DISTINCT FROM OLD.reference
        OR NEW.run_id IS DISTINCT FROM OLD.run_id
        OR (NEW.lift_run_id IS DISTINCT FROM OLD.lift_run_id AND NEW.lifted_at IS NULL)
        OR (NEW.latest_run_id IS DISTINCT FROM OLD.latest_run_id
            AND (NEW.latest_run_id IS NULL OR NEW.latest_run_id <= coalesce(OLD.latest_run_id, 0))) THEN
        RAISE EXCEPTION 'A row of payout_stop only gets its lift, once';
    END IF;
    RETURN NEW;
END;
$$;
