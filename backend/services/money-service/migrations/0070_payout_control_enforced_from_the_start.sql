SET LOCAL lock_timeout = '5s';

SELECT pg_advisory_xact_lock(hashtext('payout_control'));

SELECT incarnation FROM payout_control FOR UPDATE;

UPDATE payout_control
SET enforced_since = now(),
    evidence_max_age_seconds = 300,
    revision = revision + 1,
    changed_at = now()
WHERE enforced_since IS NULL
  AND revision = 1
  AND NOT EXISTS (SELECT 1 FROM ledger_reconciliation_run)
  AND NOT EXISTS (SELECT 1 FROM ledger_entry)
  AND NOT EXISTS (SELECT 1 FROM payout_block)
  AND NOT EXISTS (SELECT 1 FROM payout_control_command);
