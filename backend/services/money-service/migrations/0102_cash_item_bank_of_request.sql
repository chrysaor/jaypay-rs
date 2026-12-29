-- no-transaction
CREATE INDEX CONCURRENTLY IF NOT EXISTS cash_item_bank_of_request ON cash_item (account, currency, request_id)
    WHERE side = 'BANK';
