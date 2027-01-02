-- no-transaction
CREATE INDEX CONCURRENTLY IF NOT EXISTS ledger_line_posting_xid ON ledger_line (posting_xid);
