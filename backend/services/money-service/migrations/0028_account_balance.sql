ALTER TABLE ledger_line ADD COLUMN currency text NOT NULL DEFAULT 'KRW';

ALTER TABLE wallet ADD COLUMN currency text NOT NULL DEFAULT 'KRW';
ALTER TABLE wallet ADD COLUMN reserved bigint NOT NULL DEFAULT 0 CHECK (reserved >= 0);

CREATE TABLE account_balance (
    account_type text NOT NULL,
    account_owner text NOT NULL,
    currency text NOT NULL DEFAULT 'KRW',
    booked bigint NOT NULL,
    reserved bigint NOT NULL DEFAULT 0 CHECK (reserved >= 0),
    changed_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (account_type, account_owner, currency)
);

INSERT INTO account_balance (account_type, account_owner, currency, booked)
SELECT account_type, account_owner, currency, -sum(amount)
FROM ledger_line
WHERE account_type = 'MERCHANT_PAYABLES'
GROUP BY account_type, account_owner, currency;
