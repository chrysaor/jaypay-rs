CREATE TABLE merchant_term_change (
    change_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    merchant_id bigint NOT NULL,
    term text NOT NULL CHECK (term IN ('FEE_RATE', 'STATUS')),
    value_before text,
    value_after text NOT NULL,
    reason_code text NOT NULL,
    reason text NOT NULL,
    reference text,
    staff text,
    changed_at timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT merchant_term_change_names_who_changed_it
        CHECK (staff IS NOT NULL OR reason_code IN ('ENROLLED', 'HISTORY_STARTED'))
);

CREATE INDEX merchant_term_change_of_merchant ON merchant_term_change (merchant_id, change_id);

CREATE FUNCTION merchant_term_change_is_kept() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'A row of merchant_term_change is neither changed nor deleted';
END;
$$;

CREATE TRIGGER merchant_term_change_is_kept BEFORE UPDATE OR DELETE ON merchant_term_change
    FOR EACH ROW EXECUTE FUNCTION merchant_term_change_is_kept();

INSERT INTO merchant_term_change (merchant_id, term, value_before, value_after, reason_code, reason)
SELECT merchant_id, 'FEE_RATE', NULL, fee_rate_basis_points::text, 'HISTORY_STARTED',
       'The fee rate when payment-service started to keep the history of the terms of a merchant'
FROM merchant
UNION ALL
SELECT merchant_id, 'STATUS', NULL, merchant_status, 'HISTORY_STARTED',
       'The status when payment-service started to keep the history of the terms of a merchant'
FROM merchant
ORDER BY 1, 2;
