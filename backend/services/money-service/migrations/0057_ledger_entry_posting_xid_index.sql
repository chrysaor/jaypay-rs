-- no-transaction
CREATE INDEX CONCURRENTLY IF NOT EXISTS ledger_entry_posting_xid ON ledger_entry (posting_xid);
