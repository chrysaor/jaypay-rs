SET LOCAL lock_timeout = '5s';

CREATE TABLE first_payout_account (
    merchant_id bigint PRIMARY KEY REFERENCES merchant_admission,
    account_registration bigint NOT NULL CHECK (account_registration > 0),
    source text NOT NULL CHECK (source IN ('ADMISSION', 'SEED')),
    noted_at timestamptz NOT NULL DEFAULT now(),
    asked_at timestamptz,
    asked_times bigint NOT NULL DEFAULT 0 CHECK (asked_times >= 0),
    last_answer text CHECK (length(last_answer) BETWEEN 1 AND 100),
    outcome text CHECK (outcome IN ('DESIGNATED', 'REFUSED')),
    concluded_at timestamptz,
    CONSTRAINT first_payout_account_concluded_whole CHECK ((outcome IS NULL) = (concluded_at IS NULL)),
    CONSTRAINT first_payout_account_refused_with_its_reason CHECK (outcome IS DISTINCT FROM 'REFUSED' OR last_answer IS NOT NULL)
);

CREATE INDEX first_payout_account_to_ask ON first_payout_account (merchant_id) WHERE outcome IS NULL;

INSERT INTO scheduled_job (job_name) VALUES ('designate-first-payout-accounts');
