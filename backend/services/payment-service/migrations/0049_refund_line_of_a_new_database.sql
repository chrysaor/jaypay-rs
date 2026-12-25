SET LOCAL lock_timeout = '5s';

SELECT mode FROM refund_line_authority FOR UPDATE;

UPDATE refund_line_authority
SET mode = 'LEDGER',
    activated_at = now()
WHERE mode = 'LEGACY'
  AND NOT EXISTS (
    SELECT 1 FROM refund
    WHERE ledger_attempts > 0
       OR ledger_entry_key IS NOT NULL
       OR refund_status = 'NO_WALLET_TO_RECEIVE'
  );
