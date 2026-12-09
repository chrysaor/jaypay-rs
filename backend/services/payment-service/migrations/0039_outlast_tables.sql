ALTER TABLE durably_outbox RENAME TO outlast_outbox;
ALTER INDEX durably_outbox_key_order RENAME TO outlast_outbox_key_order;
CREATE VIEW durably_outbox AS SELECT * FROM outlast_outbox;
