ALTER TABLE durably_inbox RENAME TO outlast_inbox;
ALTER INDEX durably_inbox_received_at RENAME TO outlast_inbox_received_at;
CREATE VIEW durably_inbox AS SELECT * FROM outlast_inbox;
