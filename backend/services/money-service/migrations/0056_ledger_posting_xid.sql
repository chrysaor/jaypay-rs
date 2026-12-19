SET LOCAL lock_timeout = '250ms';

LOCK TABLE ledger_entry, ledger_line IN ACCESS EXCLUSIVE MODE;

ALTER TABLE ledger_entry ADD COLUMN posting_xid xid8;
ALTER TABLE ledger_line ADD COLUMN posting_xid xid8;

ALTER TABLE ledger_entry ALTER COLUMN posting_xid SET DEFAULT pg_current_xact_id();
ALTER TABLE ledger_line ALTER COLUMN posting_xid SET DEFAULT pg_current_xact_id();

ALTER TABLE ledger_entry ADD CONSTRAINT ledger_entry_posted_under_a_transaction_id
    CHECK (posting_xid IS NOT NULL) NOT VALID;
ALTER TABLE ledger_line ADD CONSTRAINT ledger_line_posted_under_a_transaction_id
    CHECK (posting_xid IS NOT NULL) NOT VALID;
