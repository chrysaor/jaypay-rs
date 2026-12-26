SET LOCAL lock_timeout = '5s';

CREATE TABLE merchant_receivable_request (
    request_id uuid PRIMARY KEY,
    approval_id bigint NOT NULL UNIQUE REFERENCES approval_request,
    merchant_id bigint NOT NULL CHECK (merchant_id > 0),
    amount bigint NOT NULL CHECK (amount > 0),
    company_account text CHECK (btrim(company_account) <> ''),
    transaction_number bigint CHECK (transaction_number > 0),
    control_incarnation uuid NOT NULL,
    control_revision bigint NOT NULL,
    merchant_lines bigint NOT NULL CHECK (merchant_lines > 0),
    receivable bigint NOT NULL,
    payable bigint NOT NULL CHECK (payable >= 0),
    CHECK (receivable - payable >= amount),
    CHECK ((company_account IS NULL) = (transaction_number IS NULL)),
    UNIQUE (request_id, company_account, transaction_number)
);

CREATE TABLE merchant_receivable_posting (
    request_id uuid PRIMARY KEY REFERENCES merchant_receivable_request,
    entry_key text NOT NULL UNIQUE REFERENCES ledger_entry,
    control_revision bigint NOT NULL,
    company_account text,
    transaction_number bigint,
    recorded_at timestamptz NOT NULL DEFAULT now(),
    FOREIGN KEY (request_id, company_account, transaction_number)
        REFERENCES merchant_receivable_request (request_id, company_account, transaction_number),
    CHECK ((company_account IS NULL) = (transaction_number IS NULL)),
    UNIQUE (company_account, transaction_number)
);

REVOKE ALL ON merchant_receivable_request, merchant_receivable_posting FROM PUBLIC, money_service;
GRANT SELECT, INSERT ON merchant_receivable_request, merchant_receivable_posting TO money_service;

CREATE VIEW merchant_receivable_check WITH (security_invoker = true) AS
WITH evidence AS (
    SELECT merchant_id::text AS merchant_id, entry_key, amount - fee AS share, 0::bigint AS kept,
           0::bigint AS collected, 0::bigint AS written_off
    FROM payment_refund
    WHERE after_payout AND amount > fee
    UNION ALL
    SELECT merchant_id::text, entry_key, 0, offset_kept, 0, 0
    FROM payout_obligation
    WHERE offset_kept > 0
    UNION ALL
    SELECT r.merchant_id::text, p.entry_key, 0, 0,
           CASE WHEN r.company_account IS NOT NULL THEN r.amount ELSE 0 END,
           CASE WHEN r.company_account IS NULL THEN r.amount ELSE 0 END
    FROM merchant_receivable_request r
    JOIN merchant_receivable_posting p USING (request_id)
    JOIN approval_request a USING (approval_id)
    WHERE a.status = 'CARRIED_OUT' AND a.outcome = p.entry_key
), expected AS (
    SELECT merchant_id, entry_key, sum(share) AS share, sum(kept) AS kept,
           sum(collected) AS collected, sum(written_off) AS written_off, count(*) AS records
    FROM evidence
    GROUP BY merchant_id, entry_key
), posted AS (
    SELECT account_owner AS merchant_id, entry_key,
           sum(amount) FILTER (WHERE currency = 'KRW') AS amount,
           count(*) AS lines
    FROM ledger_line
    WHERE account_type = 'MERCHANT_RECEIVABLES'
    GROUP BY account_owner, entry_key
)
SELECT merchant_id,
       coalesce(sum(share), 0)::bigint AS refund_shares,
       coalesce(sum(kept), 0)::bigint AS posted_offsets,
       coalesce(sum(amount), 0)::bigint AS receivable,
       count(*) FILTER (WHERE records IS DISTINCT FROM 1 OR lines IS DISTINCT FROM 1
                           OR amount IS DISTINCT FROM share - kept - collected - written_off) AS unmatched_entries,
       coalesce(sum(collected), 0)::bigint AS collected,
       coalesce(sum(written_off), 0)::bigint AS written_off
FROM expected FULL JOIN posted USING (merchant_id, entry_key)
GROUP BY merchant_id;

GRANT SELECT ON merchant_receivable_check TO money_service;
