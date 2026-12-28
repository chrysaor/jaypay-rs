SET LOCAL lock_timeout = '5s';

CREATE TABLE merchant_admission (
    merchant_id bigint PRIMARY KEY,
    business_number text NOT NULL CHECK (business_number ~ '^[0-9]{10}$'),
    representative_name text NOT NULL CHECK (length(representative_name) BETWEEN 1 AND 100),
    account_registration bigint NOT NULL CHECK (account_registration > 0),
    terms_accepted_at timestamptz NOT NULL,
    admitted_by text NOT NULL CHECK (length(admitted_by) BETWEEN 1 AND 200),
    admitted_at timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT merchant_admission_business_number_of_one_merchant UNIQUE (business_number)
);
