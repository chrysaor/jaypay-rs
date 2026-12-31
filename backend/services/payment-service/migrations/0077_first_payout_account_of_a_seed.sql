SET LOCAL lock_timeout = '5s';

ALTER TABLE first_payout_account
    ALTER COLUMN account_registration DROP NOT NULL,
    ADD COLUMN seed_run uuid,
    ADD COLUMN staff text CHECK (length(btrim(staff)) BETWEEN 1 AND 200),
    ADD COLUMN reason_code text CHECK (reason_code <> ''),
    ADD COLUMN reason text CHECK (reason <> ''),
    ADD COLUMN reference text,
    ADD COLUMN merchant_named_at timestamptz,
    ADD CONSTRAINT first_payout_account_names_an_account_or_is_refused
        CHECK (account_registration IS NOT NULL OR merchant_named_at IS NOT NULL
            OR outcome IS NOT DISTINCT FROM 'REFUSED'),
    ADD CONSTRAINT first_payout_account_seed_names_its_run
        CHECK ((source = 'SEED') = (seed_run IS NOT NULL)
            AND (seed_run IS NULL) = (staff IS NULL)
            AND (seed_run IS NULL) = (reason_code IS NULL)
            AND (seed_run IS NULL) = (reason IS NULL)
            AND (reference IS NULL OR seed_run IS NOT NULL)),
    ADD CONSTRAINT first_payout_account_named_by_its_merchant_is_designated
        CHECK (merchant_named_at IS NULL OR outcome IS NOT DISTINCT FROM 'DESIGNATED');
